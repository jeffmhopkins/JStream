# jstream-youtube

<a id="purpose"></a>
## Purpose

The client for Google sign-in and the
[YouTube Live API](https://developers.google.com/youtube/v3/live/getting-started):
broadcasts, streams, stream health, live chat and audience stats. It is optional: the
generic RTMPS output streams to YouTube with a stream key alone. It is layer 2, has no
media code and no `unsafe`, holds no state on disk and starts no threads. Every call
blocks, so the engine runs it on a control or worker thread. It must never let a token,
code or stream key reach a log, an error or `Debug` output. The rustdoc of each module
(`cargo doc -p jstream-youtube`) has the details.

<a id="map"></a>
## Map

| File | What it holds |
|---|---|
| `src/lib.rs` | The crate root and its re-exports |
| `src/http.rs` | `HttpTransport`, the crate's one seam to the network, with its request and response types |
| `src/https.rs` | `HttpsTransport`: a small blocking HTTP/1.1 client over rustls with `aws-lc-rs` |
| `src/oauth.rs` | `OAuthClient`: OAuth 2.0 for installed apps with PKCE; `Scope`; the built-in client's ID |
| `src/loopback.rs` | `LoopbackRedirect`: the one-shot `127.0.0.1` listener that takes the sign-in's code |
| `src/live.rs` | `LiveClient`: broadcasts, streams, binding, transitions, stream health; `SecretHook` |
| `src/chat.rs` | Reading a broadcast's live chat, and `ChatPoller`, which keeps to the API's pace |
| `src/stats.rs` | Audience stats with one `videos.list` call, and `ChatRate` |
| `src/fake.rs` | `FakeTransport` (feature `fake`): replays queued responses and records requests |
| `src/error.rs` | `YoutubeError`, and `is_quota` |
| `fixtures/` | JSON responses shaped after the API reference, for the tests |

<a id="invariants"></a>
## Invariants

- Tokens, codes, the client secret and stream keys travel only as `Secret`s. Errors keep
  only Google's error code and a capped, cleaned message; a response that fails to parse
  is reported by position, never quoted ([R-SEC-001](../../docs/RULES.md#R-SEC-001)).
- The refresh token is kept in the OS credential store by the host, never by this crate.
- TLS is rustls with the `aws-lc-rs` provider and the OS trust store
  ([R-DEP-006](../../docs/RULES.md#R-DEP-006)); every connect, read and write has a
  timeout, and bodies are capped at `MAX_BODY_BYTES`.
- The loopback redirect can't ask for the control token, so it checks its own address in
  `Host`, the sign-in's `state` in constant time, and a deadline per connection; the
  code is useless without the PKCE verifier, which never leaves the process.
- Chat text and author names come from strangers: control characters are replaced, they
  are capped, and nothing here interprets them ([R-SEC-005](../../docs/RULES.md#R-SEC-005)).
- `ChatPoller` never polls faster than the API asks, and backs off after errors.

<a id="testing"></a>
## Testing

`cargo test -p jstream-youtube`. The API tests run on `FakeTransport` and the JSON in
`fixtures/`, and the HTTPS tests on a TLS server on loopback with certificates made at
test time, so no test uses the network ([R-TEST-004](../../docs/RULES.md#R-TEST-004)).

<a id="pitfalls"></a>
## Pitfalls

- `BUILT_IN_CLIENT_ID` is empty until the maintainer gives its value, and while it is,
  a build has no client and the engine keeps YouTube's API features off.
- `list_broadcasts` leaves out the persistent "Stream now" broadcast; use
  `list_broadcasts_of_type` to include it.
- A count YouTube leaves out (viewers while nobody watches, a hidden like count) is
  `None`, never 0.
