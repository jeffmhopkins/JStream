<!-- @doc
id = "ADR-0281"
title = "Cast outputs serve the program over plain HTTP to the one device they cast to"
kind = "adr"
status = "proposed"
tier = "maintainer"
-->

# ADR-0281: Cast outputs serve the program over plain HTTP to the one device they cast to

<!-- @generated begin adr-status -->
> **Status:** proposed
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
The maintainer asked for an output that plays the live program on a Google Cast device
(a Chromecast, or a TV with Cast built in) on the local network: pick the device in
Settings, and when the output goes live the device shows the program.

A Cast sender doesn't push media to the device. It opens a control channel to the device
(TLS on port 8009), launches a receiver app there, and hands it a URL. The receiver then
fetches the media from that URL itself. The receiver JStream can use without registering
an app with Google, the Default Media Receiver, plays HLS over HTTP. So JStream has to
serve the stream on the local network, to a device that holds no JStream token and
doesn't trust JStream's self-signed certificate.

That is outside today's security posture, which is why this ADR is maintainer tier
([R-GOV-005](../RULES.md#R-GOV-005)):

- [R-SEC-002](../RULES.md#R-SEC-002) says every HTTP listener requires the control token
  or a paired device's token, and that a listener beyond loopback speaks TLS only
  ([ADR-0104](0104-network-listener-over-tls.md)). The media server can do neither: the
  receiver can only be given a URL, and it refuses a certificate that doesn't chain to a
  public root. [ADR-0123](0123-lan-inputs-jtunnel-and-visca.md) made a similar exception
  for JTunnel and VISCA, which are inputs. This one sends the program out.
- The program's picture and sound cross the local network unencrypted, so anyone who can
  capture traffic on that network can watch it while the output is live.
- Cast devices present a TLS certificate that the device makes for itself and changes
  from time to time, so JStream can't check it the way a browser checks a website.
  Senders that check a device at all do it through Google's device authentication
  challenge, which verifies a separate certificate chain against Google's Cast root
  certificates.

The design that doesn't touch the posture (the crate, the receiver choice, HLS and
latency, how a device is picked) is agent tier and is its own ADR.

<a id="decision"></a>
## Decision
1. **Nothing listens until a cast output is live.** The media server opens when a cast
   output starts and closes when it stops. With no cast output live, JStream has no
   extra listener. Several live cast outputs each get their own server.
2. **One device, one address.** The server binds to the engine's address on the network
   that reaches the device, on a port the system picks. It accepts connections only from
   the address the device was found at for this start, and closes any other connection
   before reading from it.
3. **One stream, behind an unguessable path.** Each start makes a fresh 128-bit random
   token from the operating system's random source. The server answers `GET` (and
   `HEAD`) only for that output's playlist and segments, under `/<token>/`, and answers
   anything else with 404. It runs no protocol actions, reads no request body, and
   serves no file from disk. The token is not a JStream credential and opens nothing
   else. It isn't stored and it changes every start.
4. **Plain HTTP, said out loud.** The stream is not encrypted on the network. Settings
   says so next to the device picker ("The picture and sound go to the device unencrypted
   over your network"), and `output.status` reports the output the way it reports
   cleartext RTMP today.
5. **The control channel is TLS without a certificate check.** JStream connects to the
   device over TLS and accepts its certificate without verifying it. The channel carries
   the receiver launch, the stream URL and playback commands. JStream does not run
   Google's device authentication challenge in this version. A device that spoofs a Cast
   device's answer on the local network could receive the stream URL, and with it the
   live program, but nothing else: no token, key or collection data goes on that
   channel. Adding device authentication later tightens this without changing the rest.
6. **Discovery is asked for, never announced.** JStream sends mDNS queries for
   `_googlecast._tcp.local` only while Settings lists devices and when a cast output
   starts (to find the device's current address). It announces nothing about itself.
7. **R-SEC-002 names the exception.** The rule gains a sentence like the one for
   JTunnel and VISCA: the cast media server is not a control listener; it opens only
   while a cast output is live, serves only that stream, and admits only the device being
   cast to.

<a id="consequences"></a>
## Consequences
- A person can play the live program on a Chromecast or Cast TV with no extra software,
  and without JStream registering a receiver app with Google.
- While a cast output is live, the program can be watched by anyone who can capture
  traffic on the local network. That's the same exposure as the device's own screen in
  the room, and the person chose it per output.
- A spoofed Cast device on the same network could be handed the stream. Device
  authentication against Google's Cast roots is the later fix, and it's an
  implementation change within this decision.
- The threat model, R-SEC-002, the outputs docs and the Settings text name the media
  server and what it exposes.
- Encrypting the stream (HTTPS with a public certificate, or a registered receiver app
  that can pin JStream's) would be a new decision that supersedes point 4.

<!-- Once accepted, only `status` and `superseded_by` may change (R-DOC-009), and the
     generated `adr-status` banner, which only `cargo xtask docs generate` writes (ADR-0038).
     A changed decision is a new ADR that supersedes this one. Not a tracked doc. -->
