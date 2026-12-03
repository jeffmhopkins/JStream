//! The plugin ABI, version 0: the only imports a plugin may have, and what they answer.
//!
//! It is **unstable**: no compatibility is promised until a later decision fixes the ABI
//! plugins are written against. Every import lives in
//! the [`MODULE`] namespace. Pointers and lengths are `i32`s read as unsigned offsets into
//! the plugin's exported memory, [`MEMORY`]. A pointer or length outside that memory
//! traps the plugin.
//!
//! - `call(ptr, len) -> status`: `len` bytes at `ptr` are one protocol `Call` as JSON.
//!   The host checks it against the plugin's capabilities and its cap of commands a second,
//!   then sends it through `Control`. Answers one of the `STATUS_*` codes and leaves a result to read.
//! - `result_len() -> len` and `result_read(ptr)`: the length of the last call's result,
//!   and a copy of it into the plugin's memory at `ptr`.
//! - `input_len() -> len` and `input_read(ptr)`: the same for the bytes the host passed
//!   to the current invocation.
//!
//! `call`, `result_read` and `input_read` take fuel for the bytes they handle before
//! handling them (1,000 units plus one per byte), so with too little left the plugin
//! stops out of fuel. When `call` returns it re-arms the plugin's wall-time deadline, so
//! the time the engine spends answering doesn't count.
//!
//! | Status | Value | Result |
//! |---|---|---|
//! | [`STATUS_OK`] | 0 | The protocol `Response`, as JSON |
//! | [`STATUS_DENIED`] | 1 | `{"denied": [<names>]}`: the commands not granted; empty when the call names none or is of a kind this version doesn't know. `Control` was not called |
//! | [`STATUS_MALFORMED`] | 2 | The parse error, as text: not UTF-8 JSON for a `Call`, or longer than 1 MiB. `Control` was not called |
//! | [`STATUS_FAILED`] | 3 | The engine's wire error, as JSON, or `{"message": …}` when the transport failed |
//! | [`STATUS_LIMITED`] | 4 | `{"limited": {"per_second": <cap>, "commands": <the call's>}}`: granted, but its commands don't fit in what is left of the cap for the last second. `Control` was not called, and the call doesn't count against the cap |
//!
//! Under `Refusals::Forbidden`, the setting the engine uses, a plugin never sees
//! [`STATUS_DENIED`] or [`STATUS_LIMITED`]: both get [`STATUS_FAILED`] with the protocol's
//! `forbidden` wire error as the result.
//!
//! An entry point is any exported function of type `() -> ()`, run by `Plugin::invoke`,
//! or by `Plugin::deliver_event` with one protocol `Event` as JSON for its input. The
//! engine hands a plugin its events through an export named `on_event`. The host never
//! calls `hello` for a plugin: it lends the plugin a session it opened, so a plugin can't
//! subscribe to events or open the binary channel.

/// The import namespace of every host function.
pub const MODULE: &str = "jstream";

/// The name the plugin's linear memory must be exported under.
pub const MEMORY: &str = "memory";

/// The host functions, by name. An import from [`MODULE`] not in this list, or from any
/// other module, refuses the plugin at load.
pub const IMPORTS: &[&str] = &[
    "call",
    "result_len",
    "result_read",
    "input_len",
    "input_read",
];

/// The call reached `Control` and succeeded: the result is the protocol `Response` as
/// JSON.
pub const STATUS_OK: i32 = 0;

/// The call names a command the plugin was not granted, or names none. It never reached
/// `Control`. The result is a JSON object `{"denied": [<names>]}` listing the commands
/// that were not granted (empty when the call names none or is of an unknown kind).
pub const STATUS_DENIED: i32 = 1;

/// The bytes were not UTF-8 JSON for a protocol `Call`, or were longer than
/// [`MAX_CALL_BYTES`]. The result is the parser's message as UTF-8 text.
pub const STATUS_MALFORMED: i32 = 2;

/// The call reached `Control` and failed. The result is the protocol's wire error as
/// JSON when the engine answered one, else `{"message": <text>}`.
pub const STATUS_FAILED: i32 = 3;

/// The call was well formed and granted, but its commands (every edit of a batch, or its
/// one action, query or history operation) don't fit in what is left of the plugin's cap
/// of commands to `Control` in the last second
/// ([`Limits::commands_per_second`](crate::Limits::commands_per_second), 50 by default).
/// It never reached `Control`, and doesn't count against the cap. The result is a JSON
/// object `{"limited": {"per_second": <cap>, "commands": <the call's>}}`. The plugin keeps
/// running; a later call gets through once its earlier commands are a second old, and a
/// batch of more commands than the cap never does.
pub const STATUS_LIMITED: i32 = 4;

/// The longest call the host reads, in bytes.
pub const MAX_CALL_BYTES: u32 = 1024 * 1024;
