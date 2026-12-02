# jstream-crash

<a id="purpose"></a>
## Purpose

Local crash reports for the apps, `jstream-daemon` and `jstream-desktop`. It installs a
panic hook that writes a short, redacted report to a folder the app names, and it keeps
the list of secrets to redact. Reports are written locally and never uploaded
([R-SEC-004](../../docs/RULES.md#R-SEC-004)). It must never hold a secret's text, never
print, and never keep global state: the app owns the `Secrets` handle. What a report
holds, and how each piece behaves, is in the rustdoc (`cargo doc -p jstream-crash`).

<a id="map"></a>
## Map

| File | What it holds |
|---|---|
| `src/lib.rs` | `install` and `install_creating` (the hook), `Program`, `Secrets` (registration, slots, `hook`), `Redacting` (a key and token store wrapper), pruning to `MAX_REPORTS` |
| `src/tests.rs` | The unit tests, and the child-process test of the real hook |

A native crash is not a panic, so this hook never sees one. On Windows the apps also
install `jstream_platform_windows::install_native_dump`, which writes a minidump into the
same folder; it lives there because this crate forbids `unsafe`.

<a id="invariants"></a>
## Invariants

- Every registered secret is replaced by `***` wherever it appears in a report, the
  message being redacted before it is cut; only a secret's length and BLAKE3 digest are
  kept ([R-SEC-001](../../docs/RULES.md#R-SEC-001)). `src/tests.rs` holds this, with the
  real hook in a child process.
- A report holds no environment, command line or settings.
- The crate never prints; it hands the app a redacted line instead
  ([R-RS-005](../../docs/RULES.md#R-RS-005)).
- No global list of secrets ([R-RS-008](../../docs/RULES.md#R-RS-008)).
- A slot keeps its newest two values, so the list stays bounded however often a token is
  refreshed; a test refreshes a slot a thousand times.

<a id="testing"></a>
## Testing

`cargo test -p jstream-crash`. One test runs its own test binary again as a child that
panics, then reads the report it wrote. Nothing needs hardware.

<a id="pitfalls"></a>
## Pitfalls

- On Windows, a file made with `create_new` takes its folder's ACL. The apps pass
  `jstream_platform_windows::create_private_file` to `install_creating` so each report is
  readable only by SYSTEM and the user.
- A thread in `Program::handled` writes no report. A `Drop` that panics while such a
  thread unwinds aborts the process, and neither panic is reported.
