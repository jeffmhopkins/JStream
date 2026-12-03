/** The release version stamped on the manifest (scripts/set-version.ts). */
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { stampManifest, streamDeckVersion } from "../scripts/set-version.ts";

test("pre-releases map into the fourth number and order below the final release", () => {
	assert.equal(streamDeckVersion("0.1.0-alpha.14"), "0.1.0.1400");
	assert.equal(streamDeckVersion("0.1.0-beta.1"), "0.1.0.10100");
	assert.equal(streamDeckVersion("0.1.0-rc.2"), "0.1.0.20200");
	assert.equal(streamDeckVersion("0.1.0"), "0.1.0.30000");
	assert.equal(streamDeckVersion("1.20.3"), "1.20.3.30000");
});

test("a hotfix beta.N.M sorts after beta.N and before beta.N+1", () => {
	assert.equal(streamDeckVersion("0.1.0-beta.1.1"), "0.1.0.10101");
	assert.equal(streamDeckVersion("0.1.0-beta.1.99"), "0.1.0.10199");
	const build = (v: string) => Number(streamDeckVersion(v).split(".")[3]);
	const order = [
		"0.1.0-alpha.20",
		"0.1.0-alpha.99.99",
		"0.1.0-beta.1",
		"0.1.0-beta.1.1",
		"0.1.0-beta.1.2",
		"0.1.0-beta.2",
		"0.1.0-beta.99.99",
		"0.1.0-rc.1",
		"0.1.0-rc.1.1",
		"0.1.0-rc.99.99",
		"0.1.0",
	];
	for (let i = 1; i < order.length; i++) {
		assert.ok(build(order[i - 1]) < build(order[i]), `${order[i - 1]} < ${order[i]}`);
	}
	assert.ok(build("0.1.0") < 65536);
});

test("versions it can't order are refused", () => {
	for (const bad of [
		"v0.1.0",
		"0.1",
		"0.1.0-alpha",
		"0.1.0-dev.1",
		"0.1.0-alpha.100",
		"0.1.0-beta.1.100",
		"0.1.0-beta.1.1.1",
		"0.1.0-beta.1.",
		"0.1.0+build",
	]) {
		assert.throws(() => streamDeckVersion(bad), Error, bad);
	}
});

test("the stamp sets the plugin's Version and leaves the Node runtime's alone", () => {
	const manifest = readFileSync("io.github.jeffmhopkins.jstream.sdPlugin/manifest.json", "utf8");
	const stamped = stampManifest(manifest, "0.1.0-alpha.14");
	assert.equal(JSON.parse(stamped).Version, "0.1.0.1400");
	assert.equal(JSON.parse(stamped).Nodejs.Version, JSON.parse(manifest).Nodejs.Version);
	assert.equal(stamped.replace('"Version": "0.1.0.1400"', `"Version": "${JSON.parse(manifest).Version}"`), manifest);
});
