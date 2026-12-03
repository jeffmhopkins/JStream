# jstream-types

<a id="purpose"></a>
## Purpose

Value types shared by every JStream crate. It is layer 0: it depends on no other JStream
crate, and it never gains I/O, state or `unsafe`. Today it holds `Rational`, an exact,
reduced rational number for frame rates and time bases (such as `30000/1001`).

<a id="map"></a>
## Map

| File | What it holds |
|---|---|
| `src/lib.rs` | The crate root and its re-exports |
| `src/rational.rs` | `Rational`: construction in lowest terms, its parts, `as_f64` and `Display` |

<a id="invariants"></a>
## Invariants

- No dependency on another JStream crate ([R-ARCH-002](../../docs/RULES.md#R-ARCH-002)).
- `#![forbid(unsafe_code)]` ([R-UNSAFE-001](../../docs/RULES.md#R-UNSAFE-001)).
- A `Rational` is always reduced, with a positive denominator; its unit tests hold that.

<a id="testing"></a>
## Testing

`cargo test -p jstream-types`. Unit tests only; nothing needs hardware.
