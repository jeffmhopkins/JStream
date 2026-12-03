# jstream-visca

<a id="purpose"></a>
## Purpose

The VISCA format for PTZ control, in both directions: JStream driving physical PTZ heads,
and a PTZ controller driving JStream's virtual cameras. It encodes and parses commands,
inquiries and replies, and Sony-style VISCA over IP framing. It is layer 0: no sockets,
no threads, no allocation and no dependencies. A message is at most 16 bytes and is held
in a fixed `Bytes`. The command bytes follow the common VISCA set that Sony's
[VISCA command list](https://pro.sony/s3/2022/09/03065933/VISCA_Command_List_v4.pdf)
documents.

<a id="map"></a>
## Map

| File | What it holds |
|---|---|
| `src/lib.rs` | `Address`, `Bytes`, `Error`, and a worked example |
| `src/command.rs` | `Command`, `Inquiry` and `Request`: what a controller sends |
| `src/reply.rs` | `Reply`, `ErrorKind` and `InquiryValue`: what a camera answers |
| `src/ip.rs` | VISCA over IP: the 8-byte header, control messages, `Sequence`, and `next_message` for a raw byte stream |

<a id="invariants"></a>
## Invariants

- Whatever parses encodes back to the same bytes, and `encode` refuses a value the
  message can't carry; the unit tests hold both.
- `Request::parse` tells malformed bytes (`Error::Syntax`) from a well-formed message this
  crate doesn't know (`Error::Unsupported`), so a virtual camera answers each correctly.
- Every parser is fuzzed: the `visca` target in `fuzz/`.

<a id="testing"></a>
## Testing

`cargo test -p jstream-visca`. Nothing needs hardware. To fuzz, see
[fuzz/README.md](../../fuzz/README.md).
