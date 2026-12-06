/**
 * The plugin's one connection to JStream, shared by every key: where JStream is and
 * the pairing (kept in the plugin's global settings), the client, the live studio
 * state, and the messages the property inspector sends about the connection.
 */
import streamDeck from "@elgato/streamdeck";
import type { JsonObject, JsonValue } from "@elgato/utils";
import { hostname } from "node:os";

import { JStreamClient, type ConnectionStatus } from "./jstream/client.ts";
import { discover } from "./jstream/discovery.ts";
import { DEFAULT_PORT } from "./jstream/protocol.ts";
import { Studio } from "./jstream/studio.ts";
import { lists } from "./lists.ts";
import { askToPair, normalizeFingerprint, pair, probeFingerprint, refreshToken } from "./jstream/tls.ts";

/** The plugin's global settings: where JStream is and what pairing gave. */
export type GlobalSettings = {
	host?: string;
	port?: number;
	/** The certificate fingerprint the person confirmed, pinned. */
	fingerprint?: string;
	/** The device token pairing, or its last refresh, gave. */
	token?: string;
	/** When to trade the token for a new one, in seconds since the Unix epoch. */
	refreshAfter?: number;
	deviceId?: string;
	/** The name this Stream Deck paired under, as JStream's device list shows it. */
	deviceName?: string;
};

export const client = new JStreamClient(`Stream Deck (${hostname()})`);
export const studio = new Studio(client);

let settings: GlobalSettings = {};

/**
 * The ask to pair (D-031) waiting for the person's answer in JStream, if any. Pairing
 * with a code meanwhile aborts it, which ends the ask in JStream too.
 */
let asking: AbortController | undefined;

/** How often a connected plugin checks whether its token is due for a refresh. */
const REFRESH_CHECK_MS = 60 * 60 * 1000;
/** When to refresh again after a JStream that gave no due time: a week, in seconds. */
const DEFAULT_REFRESH_S = 7 * 24 * 3600;
/** How long to wait after a failed refresh before trying again, in seconds. */
const RETRY_REFRESH_S = 24 * 3600;

/** Whether a refresh is under way. */
let refreshing = false;
/** No refresh is tried before this time, after one failed (seconds since the Unix epoch). */
let refreshNotBefore = 0;

/** Reads the saved pairing and connects. */
export async function start(): Promise<void> {
	settings = await streamDeck.settings.getGlobalSettings<GlobalSettings>();
	apply();
	client.on("status", (status) => {
		pushConnection().catch(logFailure);
		if (status.state === "connected") {
			refreshIfDue().catch(logRefreshFailure);
		}
	});
	studio.on("changed", () => pushLists().catch(logFailure));
	setInterval(() => {
		if (client.connected) {
			refreshIfDue().catch(logRefreshFailure);
		}
	}, REFRESH_CHECK_MS).unref();
}

/**
 * JStream's device tokens expire, so once the token is due (or its due time is unknown,
 * from an older pairing) the plugin trades it for a new one and saves that. The open
 * connection stays; the next one presents the new token. A failed refresh is tried
 * again a day later; the old token keeps working meanwhile.
 */
export async function refreshIfDue(now = Date.now() / 1000): Promise<void> {
	const { host, port, fingerprint, token, refreshAfter } = settings;
	if (refreshing || now < refreshNotBefore || !host || !port || !fingerprint || !token) {
		return;
	}
	if (refreshAfter !== undefined && now < refreshAfter) {
		return;
	}
	refreshing = true;
	try {
		const result = await refreshToken(host, port, fingerprint, token);
		// Paired again, or forgotten, meanwhile: that pairing wins.
		if (settings.token !== token) {
			return;
		}
		settings = { ...settings, token: result.token, refreshAfter: result.refreshAfter ?? now + DEFAULT_REFRESH_S };
		await streamDeck.settings.setGlobalSettings(settings as JsonObject);
		client.replaceToken(result.token);
	} catch (err) {
		refreshNotBefore = now + RETRY_REFRESH_S;
		throw err;
	} finally {
		refreshing = false;
	}
}

function logRefreshFailure(err: unknown): void {
	streamDeck.logger.warn(`device token refresh failed: ${reason(err)}`);
}

function apply(): void {
	const { host, port, fingerprint, token } = settings;
	client.setEndpoint(host && port && fingerprint && token ? { host, port, fingerprint, token } : undefined);
}

async function save(next: GlobalSettings): Promise<void> {
	settings = next;
	await streamDeck.settings.setGlobalSettings(settings as JsonObject);
	apply();
}

/** The connection as the property inspector shows it. */
function connectionPayload(): JsonObject {
	const status: ConnectionStatus = client.status;
	return {
		type: "connection",
		status: status as unknown as JsonObject,
		host: settings.host ?? "",
		port: settings.port ?? DEFAULT_PORT,
		fingerprint: settings.fingerprint ?? "",
		paired: Boolean(settings.token),
		deviceName: settings.deviceName ?? `Stream Deck (${hostname()})`,
	};
}

async function pushConnection(): Promise<void> {
	if (streamDeck.ui.action) {
		await streamDeck.ui.sendToPropertyInspector(connectionPayload());
	}
}

async function pushLists(): Promise<void> {
	if (streamDeck.ui.action) {
		await streamDeck.ui.sendToPropertyInspector({ type: "lists", lists: lists(studio.state) });
	}
}

/** What the property inspector may ask about the connection. */
type InspectorRequest =
	| { type: "hello" }
	| { type: "discover" }
	| { type: "probe"; host: string; port: number }
	| { type: "pair"; host: string; port: number; fingerprint: string; code: string; name: string }
	| { type: "ask"; host: string; port: number; fingerprint: string; name: string }
	| { type: "forget" }
	| { type: "retry" };

/** Answers a property inspector's message about the connection. Returns false for any other message. */
export async function onInspectorMessage(payload: JsonValue): Promise<boolean> {
	const request = payload as InspectorRequest;
	const reply = (message: JsonObject) => streamDeck.ui.sendToPropertyInspector(message);
	switch (request?.type) {
		case "hello":
			await reply(connectionPayload());
			await reply({ type: "lists", lists: lists(studio.state) });
			return true;
		case "discover":
			await reply({ type: "discovered", found: (await discover()) as unknown as JsonObject[] });
			return true;
		case "probe":
			try {
				const host = String(request.host).trim();
				const port = Number(request.port) || DEFAULT_PORT;
				await reply({ type: "probed", host, port, fingerprint: await probeFingerprint(host, port) });
			} catch (err) {
				await reply({ type: "failed", step: "probe", message: reason(err) });
			}
			return true;
		case "pair":
		case "ask":
			if (request.type === "ask") {
				// One ask at a time: pressing Connect again keeps waiting on the first.
				if (asking || settings.token) {
					return true;
				}
				asking = new AbortController();
			} else {
				asking?.abort();
			}
			// "ask" pairs once the person presses Allow in JStream (D-031), trusting the
			// certificate the probe saw; "pair" trades the code the person typed (D-031).
			try {
				const fingerprint = normalizeFingerprint(String(request.fingerprint));
				if (!fingerprint) {
					throw new Error("the fingerprint isn't one JStream gave");
				}
				const host = String(request.host).trim();
				const port = Number(request.port) || DEFAULT_PORT;
				const name = String(request.name || `Stream Deck (${hostname()})`).trim().slice(0, 64);
				const result =
					request.type === "ask"
						? await askToPair(host, port, fingerprint, name, asking?.signal)
						: await pair(host, port, fingerprint, String(request.code), name);
				await save({
					host,
					port,
					fingerprint,
					token: result.token,
					refreshAfter: result.refreshAfter,
					deviceId: result.deviceId,
					deviceName: name,
				});
				await reply({ type: "paired" });
				await pushConnection();
			} catch (err) {
				await reply({ type: "failed", step: request.type, message: reason(err) });
			} finally {
				if (request.type === "ask") {
					asking = undefined;
				}
			}
			return true;
		case "forget":
			await save({});
			await pushConnection();
			return true;
		case "retry":
			client.retry();
			return true;
		default:
			return false;
	}
}

function logFailure(err: unknown): void {
	streamDeck.logger.error(`property inspector update failed: ${reason(err)}`);
}

function reason(err: unknown): string {
	if (err instanceof Error) {
		const code = (err as NodeJS.ErrnoException).code;
		switch (code) {
			case "ECONNREFUSED":
				return "Nothing answered on that port. Is JStream's network access on, and is the port right?";
			case "ENOTFOUND":
			case "EAI_AGAIN":
				return "That name can't be found on the network. Try the computer's IP address.";
			case "EHOSTUNREACH":
			case "ENETUNREACH":
			case "ETIMEDOUT":
				return "That address can't be reached from this computer.";
		}
		return err.message;
	}
	return String(err);
}
