<!-- @doc
id = "ADR-0283"
title = "A phone's camera reaches a scene over the paired network listener"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0283: A phone's camera reaches a scene over the paired network listener

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
The maintainer asked for a source whose picture and sound come from a phone on the local
network. The source gives a link. The person opens it on the phone, and the phone sends
its camera and microphone to JStream with low latency. It works on the local network
only. The same link should always feed the same source, across sessions, so each phone
can keep its own link.

These constraints shape the design:

- **A browser shares its camera only from a secure context.** A phone browser opens
  `getUserMedia` (camera and microphone) and WebCodecs (the encoder) only on `https://`
  or `localhost`. A page from `http://192.168.x.y` gets neither. JStream already has an
  `https://` listener on the network: the opt-in network listener with its self-signed
  certificate, which a browser accepts once after the person compares the fingerprint
  ([ADR-0104](0104-network-listener-over-tls.md)). A phone that paired on `/pair`
  ([ADR-0044](0044-pairing-remote-browsers.md),
  [ADR-0047](0047-browser-pairing-page-and-device-cookie.md)) holds a device token in a
  cookie and can open the protocol's WebSocket there.
- **WebRTC would need a new socket and a new crypto stack.** WebRTC media runs over UDP
  with DTLS-SRTP and ICE. That means a UDP socket beyond loopback, which
  [R-SEC-002](../RULES.md#R-SEC-002) would have to name, as it names JTunnel's, VISCA's,
  and the mDNS responder's. Each of those exceptions was a
  maintainer-tier posture call. A Rust WebRTC stack also brings its own DTLS (str0m's
  pure-Rust backend, or webrtc-rs), which sits beside the rustls-only TLS rule
  ([R-DEP-006](../RULES.md#R-DEP-006)). On one local network, WebRTC's main gains (NAT
  traversal and loss recovery across the internet) count for little.
- **Decoding is the OS's job.** A phone's H.264 is video received from the network.
  [ADR-0140](0140-source-types-and-decoding-scope-v3.md) has the OS or GPU-vendor
  decoder decode it. On Linux, Cisco's OpenH264 never decodes a stream received from the
  network, and the FFmpeg fallback of [ADR-0072](0072-linux-media-file-decoding.md) is
  for media files only. That leaves VA-API there.

None of this changes what a remote client is trusted to do: a paired device already has
full access (ADR-0044), and this design opens no listener, socket, port or token-free
path. So this ADR is agent tier ([R-GOV-005](../RULES.md#R-GOV-005)).

<a id="decision"></a>
## Decision
1. **A `remote_camera` source kind.** Add Source offers it as **Phone camera**. Its
   picture is what the device sends, at the device's size, read by the render thread as
   a capture, like a webcam's. It shows nothing until a device first sends, and keeps
   its last picture when the device stops, as a webcam that stops does. Its sound is the
   device's microphone, which plays through
   the mixer like any source's sound, with a strip in the Mixer. One device feeds a
   source at a time.
2. **It rides the network listener, and nothing else listens.** The phone's page and its
   media both go through the network listener (ADR-0104): TLS only, device tokens only,
   with the usual `Host`, `Origin` and `Sec-Fetch-Site` checks. The source opens no
   listener, socket or port of its own, and adds no request answered without a token.
   [R-SEC-002](../RULES.md#R-SEC-002) is unchanged. With network access off, the source
   says so in its properties and in `source.status`, and names the setting that turns it
   on ("Allow devices on my network").
3. **The link is the source's, and it doesn't change.** Each source's link is
   `https://<address>:<port>/camera/<source id>`. The source ID is the graph's stable ID,
   so the link is the same in every session for as long as the source exists, and the
   person can bookmark it or add it to the phone's home screen. `<address>` is the host's
   network address the certificate names, and `<port>` is the network listener's. The
   link holds no secret: it works only for a paired device.
4. **The camera page.** `GET /camera/<source id>` is a small static page built into
   `jstream-server`, like `/pair`, under the same nonce CSP. Unlike `/pair`, it is served
   only to a request that presents a device token. A request without one gets the
   refusal a UI path gets today, a `401` whose static page links to
   `/pair?next=/camera/<source id>`, so the camera link is where the phone goes after
   pairing and nothing new is answered before the token check. The page holds no engine
   data, and changes nothing until the person taps **Start camera**.
5. **The QR code pairs the phone the first time.** The source's properties show the link
   and its QR code. Pairing a new phone is the existing pairing, started from there:
   **Pair a phone** calls `pairing.start` and shows a QR code for
   `/pair?next=/camera/<source id>#<code>`. The pair page fills its code field from the
   fragment, which the browser never sends to the server, and after pairing it goes to
   `next`. It follows `next` only when it is a `/camera/<id>` path on its own origin.
   The code and its QR code appear only in the host's UI and never in any source's
   picture, so they never reach the program. A paired phone keeps its device cookie for
   30 days, renewed with use (ADR-0047), so its bookmarked link needs no new code.
6. **The phone encodes, with what the browser has.** The page captures with
   `getUserMedia`, encodes video with WebCodecs' `VideoEncoder` as H.264 (Annex B,
   `latencyMode: "realtime"`, a keyframe every 2 s and when the engine asks), and sends
   sound as 48 kHz 16-bit PCM blocks of 10 ms from an `AudioWorklet`. PCM needs no audio
   codec on either side, and a phone's microphone at that rate is under 1.6 Mbit/s,
   which a local network carries easily. The source's settings choose the picture size
   (720p by default, or 1080p), the frame rate, the bit rate, whether sound is sent, and
   which camera the page starts with. The page can flip cameras.
7. **The media goes on the device's own protocol connection.** The page opens the
   protocol's WebSocket with its device cookie, sends `camera.attach { source }`, and
   gets a channel. It then sends its video and sound as binary WebSocket messages on
   that channel: two new `StreamKind` values for client-to-engine frames, in the binary
   frame format the preview already uses. The server checks each one against its bounds
   (one attached channel, the size limit, a known kind) and refuses anything else. A
   second device attaching to the same source takes over: the engine ends the first
   one's channel with a reason, and that page says so. Closing the connection detaches.
8. **Latency over completeness.** The page drops video frames while its WebSocket holds
   more than about 100 ms of unsent data, and its next frame is a keyframe. The engine
   shows the newest decoded picture, with no video buffer. Sound is stamped on the media
   clock as it arrives and goes to its mixer input as a browser page's sound does, so the
   mixer's own drift handling holds it in time. The engine asks for a keyframe (a
   `camera.keyframe` event) when it can't decode.
9. **The OS decodes.** H.264 goes through a new `Codecs::received_video_decoder`, for
   video the engine didn't encode. Windows decodes it with Media Foundation and macOS
   with VideoToolbox, through their `video_decoder`. Linux decodes it with VA-API only,
   never OpenH264 (ADR-0140) or FFmpeg (ADR-0072); until that is built, Linux refuses it
   and the source says so.
10. **Protocol.** The kind, `camera.attach`, the two stream kinds and `camera.keyframe`
    are a protocol version bump, landed as [waves › Protocol versions](../runbooks/waves.md#protocol)
    says.

<a id="consequences"></a>
## Consequences
- A phone, tablet or laptop with a current browser becomes a camera with no app to
  install. Each source keeps one link, so each phone can keep its own.
- The phone must be on the same network, network access must be on, and the browser
  must accept JStream's certificate once.
- TCP carries the media, so a burst of loss on Wi-Fi delays it a little rather than
  losing it. Dropping to a keyframe on the page and showing only the newest picture
  bound that delay. If real use shows it isn't enough, WebRTC over a new socket would be
  its own ADR, maintainer tier for the socket.
- A phone paired this way has a paired device's full access, as every paired device
  does. Limiting what a device token may do (ADR-0104's "out of scope") would let a
  camera-only phone hold less, and is its own decision.
- A browser without WebCodecs' H.264 encoder can't send. The page says so instead of
  failing silently.
- If the host's address changes, the bookmarked link changes with it. The certificate
  renewal of ADR-0104 §6 already tells the person.
- `jstream-server` gains the camera page and the binary ingest path, `jstream-sources`
  the kind, `jstream-platform` the decoder config's origin, the platform crates their
  decoder routing, and `jstream-ui` the link, QR code and pairing in the source's
  properties.

<!-- Once accepted, only `status` and `superseded_by` may change (R-DOC-009), and the
     generated `adr-status` banner, which only `cargo xtask docs generate` writes (ADR-0038).
     A changed decision is a new ADR that supersedes this one. Not a tracked doc. -->
