//! The command line: a small hand-rolled parser.
//!
//! There is no parser crate because the grammar is small and the part that matters most,
//! a sequence of fixed-arity edits named by their protocol command names, wouldn't fit a
//! derive-based parser: it would be a trailing list of raw strings parsed by hand anyway.
//! A crate would add a dependency tree for the few global options and the help text. The
//! parser is pure (`&[String]` in, a typed [`Invocation`] out), so the environment and
//! the token file are read by the connector, not here.
//!
//! Shape: `jstream-cli [global options] <command> [command options] [arguments]`. Global
//! options come before the command. Edits are named by their protocol command names
//! (`scene.create`), so the CLI maps one to one onto the protocol (R-ARCH-001).

use crate::bench::{self, BenchOptions, Scenario};
use crate::exit::CliError;
use jstream_control::protocol::{
    Action, Batch, BlendMode, Blending, Chord, Crop, DeviceId, Edit, EffectsSpace, Finite32,
    FitMode, IdempotencyKey, ItemGeometry, ItemId, ItemTransform, OutputId, OutputKind,
    ProbeStream, Query, Rev, RtmpTarget, SceneId, SceneRole, Size, SourceId, SourceKind,
    TransitionPresetId, Vec2,
};

/// The help text, printed by `help`, `--help` and `-h`.
pub const USAGE: &str = "\
jstream-cli: drive a JStream engine from the command line

Usage: jstream-cli [global options] <command> [arguments]

Global options (before the command):
  --json               machine output: one JSON value per line on stdout,
                       errors as JSON on stderr
  --url <url>          the engine's WebSocket API, `ws://<host>:<port>` (the path
                       defaults to /api/v1/ws); plain ws:// only, no TLS yet
  --token-file <path>  the file holding the control token (default: the
                       JSTREAM_TOKEN_FILE environment variable)
  --mock               use an in-memory mock engine instead; it starts empty at
                       rev 0 for each run. Needs a build with the `mock` cargo
                       feature
  --mock-output <id>   with --mock: add a stopped output (repeatable)
  -h, --help           print this help

Commands:
  version                          print the CLI and protocol versions (no connection)
  hello                            handshake with the engine and print the session
  state get                        print the whole collection state (query state.get)
  scene list                       list the scenes (query scene.list)
  scene switch <scene-id> [--preset <preset-id>]
                                   put a scene on program, with its transition
                                   (action scene.switch)
  scene warm <scene-id> [--wait]   warm a scene ahead of a switch to it, past the
                                   warm count and GPU limit (action scene.warm);
                                   with --wait, return once it is ready, or exit 6
                                   if it stops being warm first
  scene cool <scene-id>            let go of a scene `scene warm` warmed (action
                                   scene.cool)
  studio get                       print the scenes on program and preview, and the
                                   warm scenes (query studio.get)
  studio set-preview <scene-id>    put a scene on preview (action studio.set_preview)
  capture targets                  list the displays, windows and webcams to capture
                                   (query capture.targets)
  font list                        list the installed fonts, each with its family,
                                   style and path (query font.list)
  profile get [<seconds>]          where the engine's time went over the last 5 (or
                                   <seconds>, up to 60) seconds: per drawing thread,
                                   item, source and thread, as JSON (query profile.get)
  quality probe <output-id> [<frames>]
                                   PSNR and SSIM of a running output's next 3 (or
                                   <frames>, up to 10) encoded frames against what its
                                   encoder was given, as JSON (query quality.probe)
  source list                      list the sources (query source.list)
  source sizes                     each source's size, and why one failed to load (query source.sizes)
  filter assets                    each file a video filter reads, and why one failed to load (query filter.assets)
  item list <scene-id>             list a scene's items, bottom first (query item.list)
  item show|hide|toggle <item-id> [--scene <scene-id>]
                                   show or hide an item with its own effect (actions
                                   item.show, item.hide, item.toggle)
  output list                      list the configured outputs (query output.list)
  output status <output-id>        report an output's state and whether its stream
                                   key is set (query output.status)
  video snapshot                   the program mix as a PNG (query video.snapshot)
  output start <output-id>         start an output (action output.start)
  output stop <output-id>          stop an output (action output.stop)
  output set-key <output-id> [--key-file <path>]
                                   store the output's stream key (action
                                   output.set_key), read from the file or else from
                                   stdin; never from the command line
  output clear-key <output-id>     remove the output's stream key (action
                                   output.clear_key)
  pair                             start pairing a device and print its one-time
                                   code, open for 2 minutes (action pairing.start)
  device list                      list the paired devices (query device.list)
  device revoke <device-id>        revoke a paired device and close its
                                   connections (action device.revoke)
  collection info                  the open project file, whether it has unsaved
                                   changes, and the recent ones (query
                                   collection.info)
  collection open <path> [--discard-unsaved]
                                   open a project; outputs stop and undo is
                                   cleared; refused while the open project has
                                   unsaved changes, unless told to drop them
                                   (action collection.open)
  collection new <path> [--discard-unsaved]
                                   create an empty project and open it (action
                                   collection.new)
  collection save                  write the changes to the project file
                                   (action collection.save)
  collection revert                drop the unsaved changes and load the
                                   project file again (action collection.revert)
  collection save-as <path>        save the project to a new file, which is the
                                   open project from then on (action
                                   collection.save_as)
  edit [--expected-rev <rev>] [--idempotency-key <key>] <edit>...
                                   apply the edits as one atomic batch
  events [--count <n>]             print events as they arrive; stop after <n>
  bench --out <dir> [--scenario <name>,...] [--seconds <n>]
        [--switch-every <ms>] [--preset <preset-id>] [--gates <file>]
        [--media <file>]
                                   run a standard load on the engine for <n>
                                   seconds (default 20, 5 to 60): record the
                                   program to <dir>, switch scenes every <ms>
                                   (default 4000) with the transition (default
                                   fade), then remove it all and write
                                   report.json, summary.md and each switch's
                                   frame sheet to <dir>. Exits 4 when a gate
                                   fails: by default any dropped frame or packet,
                                   a skipped render tick, a program frame over
                                   budget or a recording under 98% of the
                                   program's rate; 5 when a run couldn't finish.
                                   <file> is JSON naming other limits (see the
                                   README)
  mcp [--tools full|compact]       serve MCP on stdin/stdout (one JSON-RPC message
                                   per line) over this connection, until stdin ends.
                                   `compact` offers a dozen tools instead of one per
                                   protocol noun, for a small local model
  help                             print this help

Edits (each is its protocol command name followed by its arguments):
  scene.create <scene-id> <name> [role:scene|role:group]
  scene.rename <scene-id> <name>
  scene.delete <scene-id>
  scene.reorder <scene-id> <index>
  scene.set_role <scene-id> scene|group
  source.create <source-id> <name> builtin:<kind> | scene:<scene-id>
  source.rename <source-id> <name>
  source.duplicate <source-id> <new-source-id> <name>
  source.delete <source-id>
  item.add <scene-id> <item-id> <source-id>
  item.remove <item-id>
  item.reorder <item-id> <index>
  item.move <item-id> <scene-id> <index>
  item.set_visible <item-id> true|false
  item.set_locked <item-id> true|false
  item.set_effects_space <item-id> box|canvas
  item.set_source <item-id> <source-id>
  item.set_opacity <item-id> <0..4>
  item.set_blend <item-id> normal|additive|multiply|screen|overlay|darken|lighten
                 |difference|exclusion
  item.set_crop <item-id> <left> <top> <right> <bottom>
  item.set_transform <item-id> <x> <y> <scale-x> <scale-y> <rotation-deg>
  item.set_geometry <item-id> <center-x> <center-y> <width> <height> <rotation-deg>
                    stretch|fit|fill
  canvas.set_size <width> <height>
  output.create <output-id> <rtmp-url>
  output.set_target <output-id> <rtmp-url>
  output.set_path <output-id> <file-path>
  output.delete <output-id>
  hotkey.set <chord> <action> <id>
                    bind a chord such as Ctrl+Digit1 or F1 to scene.switch
                    <scene-id>, or to output.start, output.stop or
                    output.clear_key <output-id>
  hotkey.clear <chord>
  An <rtmp-url> is the ingest server, rtmp://host[:port]/app or rtmps://...,
  without the stream key: set that with `output set-key`.
  item.add fits a display, window or webcam source to the canvas, and places any
  other source at 1:1; item.set_geometry in the same batch overrides either.

Exit codes: 0 ok, 1 output error, 2 usage, 3 disconnected, 4 bench gate failed,
5 bench couldn't run, 6 a waited-for scene stopped being warm, 10-20 engine errors
(see the README for the full table).
";

/// Where the CLI gets its `Control` session from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Connection {
    /// The engine over its WebSocket API.
    Remote {
        /// `--url`: the engine's WebSocket URL. Required to connect.
        url: Option<String>,
        /// `--token-file`: the file holding the control token. Without it the connector
        /// reads `JSTREAM_TOKEN_FILE`.
        token_file: Option<String>,
    },
    /// A fresh in-memory `MockEngine` with these outputs, all stopped.
    Mock {
        /// Outputs to create before connecting.
        outputs: Vec<OutputId>,
    },
}

/// A parsed command line.
#[derive(Clone, Debug, PartialEq)]
pub struct Invocation {
    /// `--json`: machine output.
    pub json: bool,
    /// Which engine to talk to.
    pub connection: Connection,
    /// What to do.
    pub command: Command,
}

/// One CLI command.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Print the help text.
    Help,
    /// Print the CLI and protocol versions without connecting.
    Version,
    /// Handshake and print the welcome.
    Hello,
    /// Run a query.
    Query(Query),
    /// Run an action.
    Action(Action),
    /// Run `output.set_key`, with the key read when the command runs: from `key_file`,
    /// or else from the input (stdin). The key is never an argument, so it stays out of
    /// shell history and the process list.
    SetKey {
        /// The output whose key to set.
        output_id: OutputId,
        /// `--key-file`: the file holding the key.
        key_file: Option<String>,
    },
    /// Apply a batch of edits.
    Edit(Batch),
    /// `scene warm <id> --wait`: run `scene.warm`, then wait until `studio.get` or a
    /// `studio.warm_changed` reports the scene ready.
    WarmAndWait(SceneId),
    /// Print events, stopping after `count` if given.
    Events {
        /// How many events to print before exiting.
        count: Option<u64>,
    },
    /// Serve MCP on stdin and stdout over the session, until stdin ends.
    Mcp {
        /// Offer the compact tool profile (`--tools compact`) instead of the full one.
        compact: bool,
    },
    /// Run the load bench and judge it against its gates.
    Bench(BenchOptions),
}

fn usage(message: impl Into<String>) -> CliError {
    CliError::Usage(message.into())
}

/// Whether the global options ask for `--json`, read the way [`parse`] reads them (the
/// values after `--mock-output`, `--url` and `--token-file` are skipped; reading stops at
/// the command, at `--help` and
/// at an unknown option). Lets a usage error be reported as JSON when parsing fails.
pub fn json_requested(args: &[String]) -> bool {
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--json" => return true,
            "--mock" => {}
            "--mock-output" | "--url" | "--token-file" => {
                rest.next();
            }
            _ => return false,
        }
    }
    false
}

/// Parses the arguments after the program name.
pub fn parse(args: &[String]) -> Result<Invocation, CliError> {
    let mut json = false;
    let mut mock = false;
    let mut outputs = Vec::new();
    let mut url = None;
    let mut token_file = None;
    let mut rest = args;
    while let Some((first, tail)) = rest.split_first() {
        if !first.starts_with('-') {
            break;
        }
        rest = tail;
        match first.as_str() {
            "--json" => json = true,
            "--mock" => mock = true,
            "--mock-output" => {
                let (id, tail) = rest
                    .split_first()
                    .ok_or_else(|| usage("`--mock-output` needs an output ID"))?;
                outputs.push(OutputId::new(id.as_str()));
                rest = tail;
            }
            "--url" | "--token-file" => {
                let (value, tail) = rest
                    .split_first()
                    .ok_or_else(|| usage(format!("`{first}` needs a value")))?;
                let slot = if first == "--url" {
                    &mut url
                } else {
                    &mut token_file
                };
                if slot.replace(value.clone()).is_some() {
                    return Err(usage(format!("`{first}` given twice")));
                }
                rest = tail;
            }
            "-h" | "--help" => {
                return Ok(Invocation {
                    json,
                    connection: Connection::Remote {
                        url: None,
                        token_file: None,
                    },
                    command: Command::Help,
                });
            }
            other => return Err(usage(format!("unknown option `{other}`"))),
        }
    }
    if !mock && !outputs.is_empty() {
        return Err(usage("`--mock-output` needs `--mock`"));
    }
    if mock && (url.is_some() || token_file.is_some()) {
        return Err(usage(
            "`--mock` can't be combined with `--url` or `--token-file`",
        ));
    }
    let connection = if mock {
        Connection::Mock { outputs }
    } else {
        Connection::Remote { url, token_file }
    };
    let command = parse_command(rest)?;
    Ok(Invocation {
        json,
        connection,
        command,
    })
}

fn parse_command(args: &[String]) -> Result<Command, CliError> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let command = match words.as_slice() {
        [] => return Err(usage("missing command; try `jstream-cli help`")),
        ["help"] => Command::Help,
        ["version"] => Command::Version,
        ["hello"] => Command::Hello,
        ["state", "get"] => Command::Query(Query::StateGet),
        ["scene", "list"] => Command::Query(Query::SceneList),
        ["scene", "switch", id] => Command::Action(Action::SceneSwitch {
            scene_id: SceneId::new(*id),
            preset_id: None,
            via: Vec::new(),
        }),
        ["scene", "switch", id, "--preset", preset] => Command::Action(Action::SceneSwitch {
            scene_id: SceneId::new(*id),
            preset_id: Some(TransitionPresetId::new(*preset)),
            via: Vec::new(),
        }),
        ["scene", "warm", id] => Command::Action(Action::SceneWarm {
            scene_id: SceneId::new(*id),
        }),
        ["scene", "warm", id, "--wait"] => Command::WarmAndWait(SceneId::new(*id)),
        ["scene", "cool", id] => Command::Action(Action::SceneCool {
            scene_id: SceneId::new(*id),
        }),
        ["studio", "get"] => Command::Query(Query::StudioGet),
        ["studio", "set-preview", id] => Command::Action(Action::StudioSetPreview {
            scene_id: SceneId::new(*id),
        }),
        ["capture", "targets"] => Command::Query(Query::CaptureTargets),
        ["font", "list"] => Command::Query(Query::FontList),
        ["profile", "get"] => Command::Query(Query::ProfileGet {
            seconds: None,
            top: None,
        }),
        ["profile", "get", seconds] => Command::Query(Query::ProfileGet {
            seconds: Some(number(seconds, "seconds")?),
            top: None,
        }),
        ["quality", "probe", id, rest @ ..] => {
            let frames = match rest {
                [] => None,
                [frames] => Some(number(frames, "frames")?),
                _ => return Err(usage("quality probe takes an output ID and a frame count")),
            };
            Command::Query(Query::QualityProbe {
                stream: ProbeStream::Output {
                    output_id: OutputId::new(*id),
                },
                frames,
            })
        }
        ["source", "list"] => Command::Query(Query::SourceList),
        ["source", "sizes"] => Command::Query(Query::SourceSizes),
        ["filter", "assets"] => Command::Query(Query::FilterAssets),
        ["item", "list", id] => Command::Query(Query::ItemList {
            scene_id: SceneId::new(*id),
        }),
        ["item", verb @ ("show" | "hide" | "toggle"), id, rest @ ..] => {
            let scene_id = match rest {
                [] => None,
                ["--scene", scene] => Some(SceneId::new(*scene)),
                _ => return Err(usage(format!("wrong arguments for `item {verb}`"))),
            };
            let item_id = ItemId::new(*id);
            Command::Action(match *verb {
                "show" => Action::ItemShow { item_id, scene_id },
                "hide" => Action::ItemHide { item_id, scene_id },
                _ => Action::ItemToggle { item_id, scene_id },
            })
        }
        ["output", "status", id] => Command::Query(Query::OutputStatus {
            output_id: OutputId::new(*id),
        }),
        ["video", "snapshot"] => Command::Query(Query::VideoSnapshot),
        ["output", "start", id] => Command::Action(Action::OutputStart {
            output_id: OutputId::new(*id),
        }),
        ["output", "stop", id] => Command::Action(Action::OutputStop {
            output_id: OutputId::new(*id),
        }),
        ["output", "list"] => Command::Query(Query::OutputList),
        ["output", "set-key", id, rest @ ..] => parse_set_key(id, rest)?,
        ["output", "clear-key", id] => Command::Action(Action::OutputClearKey {
            output_id: OutputId::new(*id),
        }),
        ["collection", "info"] => Command::Query(Query::CollectionInfo),
        ["collection", "open", path, rest @ ..] => Command::Action(Action::CollectionOpen {
            path: (*path).to_owned(),
            discard_unsaved: discard_flag(rest)?,
        }),
        ["collection", "new", path, rest @ ..] => Command::Action(Action::CollectionNew {
            path: (*path).to_owned(),
            discard_unsaved: discard_flag(rest)?,
        }),
        ["collection", "save"] => Command::Action(Action::CollectionSave),
        ["collection", "revert"] => Command::Action(Action::CollectionRevert),
        ["collection", "save-as", path] => Command::Action(Action::CollectionSaveAs {
            path: (*path).to_owned(),
        }),
        ["pair"] => Command::Action(Action::PairingStart),
        ["device", "list"] => Command::Query(Query::DeviceList),
        ["device", "revoke", id] => Command::Action(Action::DeviceRevoke {
            device_id: DeviceId::new(*id),
        }),
        ["edit", rest @ ..] => Command::Edit(parse_batch(rest)?),
        ["events", rest @ ..] => parse_events(rest)?,
        ["bench", rest @ ..] => parse_bench(rest)?,
        ["mcp"] | ["mcp", "--tools", "full"] => Command::Mcp { compact: false },
        ["mcp", "--tools", "compact"] => Command::Mcp { compact: true },
        [word, ..] => {
            let known = [
                "help",
                "version",
                "hello",
                "state",
                "scene",
                "source",
                "item",
                "output",
                "video",
                "studio",
                "edit",
                "events",
                "mcp",
                "pair",
                "device",
                "collection",
                "bench",
            ];
            return Err(if known.contains(word) {
                usage(format!(
                    "wrong arguments for `{word}`; try `jstream-cli help`"
                ))
            } else {
                usage(format!("unknown command `{word}`; try `jstream-cli help`"))
            });
        }
    };
    Ok(command)
}

/// `output set-key <id> [--key-file <path>]`. Anything else after the ID is refused
/// without being repeated, since it may be the key itself.
fn parse_set_key(id: &str, args: &[&str]) -> Result<Command, CliError> {
    let key_file = match args {
        [] => None,
        ["--key-file", path] => Some((*path).to_owned()),
        ["--key-file"] => return Err(usage("`--key-file` needs a path")),
        _ => {
            return Err(usage(
                "`output set-key` reads the key from stdin or `--key-file <path>`, \
                 never from the command line",
            ));
        }
    };
    Ok(Command::SetKey {
        output_id: OutputId::new(id),
        key_file,
    })
}

/// The optional `--discard-unsaved` after `collection open` and `collection new`.
fn discard_flag(args: &[&str]) -> Result<bool, CliError> {
    match args {
        [] => Ok(false),
        ["--discard-unsaved"] => Ok(true),
        _ => Err(usage(
            "`collection open` and `collection new` take a path and, to drop the open \
             project's unsaved changes, `--discard-unsaved`",
        )),
    }
}

fn parse_events(mut args: &[&str]) -> Result<Command, CliError> {
    let mut count = None;
    while let Some((&option, rest)) = args.split_first() {
        match (option, rest) {
            ("--count", [n, rest @ ..]) => {
                count = Some(number::<u64>(n, "--count")?);
                args = rest;
            }
            _ => return Err(usage(format!("unexpected `{option}` after `events`"))),
        }
    }
    Ok(Command::Events { count })
}

fn parse_bench(mut args: &[&str]) -> Result<Command, CliError> {
    let mut options = BenchOptions {
        scenarios: Scenario::ALL.to_vec(),
        seconds: bench::DEFAULT_SECONDS,
        switch_ms: bench::DEFAULT_SWITCH_MS,
        preset: bench::DEFAULT_PRESET.into(),
        out: String::new(),
        gates: None,
        media: None,
    };
    let mut out = None;
    while let Some((&option, rest)) = args.split_first() {
        let [value, rest @ ..] = rest else {
            return Err(usage(format!("unexpected `{option}` after `bench`")));
        };
        match option {
            "--out" => out = Some((*value).to_owned()),
            "--scenario" => {
                options.scenarios = Scenario::parse(value).ok_or_else(|| {
                    let names: Vec<&str> = Scenario::EVERY.iter().map(|s| s.name()).collect();
                    usage(format!(
                        "unknown scenario `{value}`: {} or all",
                        names.join(", ")
                    ))
                })?;
            }
            "--seconds" => {
                options.seconds = number(value, "--seconds")?;
                if !(bench::MIN_SECONDS..=bench::MAX_SECONDS).contains(&options.seconds) {
                    return Err(usage(format!(
                        "`--seconds` is {} to {}",
                        bench::MIN_SECONDS,
                        bench::MAX_SECONDS
                    )));
                }
            }
            "--switch-every" => options.switch_ms = number(value, "--switch-every")?,
            "--preset" => options.preset = (*value).to_owned(),
            "--gates" => options.gates = Some((*value).to_owned()),
            "--media" => options.media = Some((*value).to_owned()),
            _ => return Err(usage(format!("unexpected `{option}` after `bench`"))),
        }
        args = rest;
    }
    options.out = out.ok_or_else(|| usage("`bench` needs `--out <dir>`"))?;
    Ok(Command::Bench(options))
}

fn parse_batch(mut args: &[&str]) -> Result<Batch, CliError> {
    let mut expected_rev = None;
    let mut idempotency_key = None;
    loop {
        match args {
            ["--expected-rev", rev, rest @ ..] => {
                expected_rev = Some(Rev(number(rev, "--expected-rev")?));
                args = rest;
            }
            ["--idempotency-key", key, rest @ ..] => {
                idempotency_key = Some(IdempotencyKey::new(*key));
                args = rest;
            }
            [option @ ("--expected-rev" | "--idempotency-key")] => {
                return Err(usage(format!("`{option}` needs a value")));
            }
            _ => break,
        }
    }
    let mut edits = Vec::new();
    while !args.is_empty() {
        let (edit, rest) = parse_edit(args)?;
        edits.push(edit);
        args = rest;
    }
    if edits.is_empty() {
        return Err(usage(
            "`edit` needs at least one edit; try `jstream-cli help`",
        ));
    }
    Ok(Batch {
        edits,
        expected_rev,
        idempotency_key,
        ends_gesture: None,
    })
}

/// How many arguments each edit takes, after its name.
fn arity(name: &str) -> Option<usize> {
    Some(match name {
        "scene.delete" | "source.delete" | "item.remove" | "output.delete" | "hotkey.clear" => 1,
        "scene.create"
        | "scene.rename"
        | "scene.reorder"
        | "scene.set_role"
        | "source.rename"
        | "item.reorder"
        | "item.set_visible"
        | "item.set_locked"
        | "item.set_effects_space"
        | "item.set_source"
        | "item.set_opacity"
        | "item.set_blend"
        | "output.create"
        | "output.set_target"
        | "output.set_path"
        | "canvas.set_size" => 2,
        "source.create" | "source.duplicate" | "item.add" | "item.move" | "hotkey.set" => 3,
        "item.set_crop" => 5,
        "item.set_transform" => 6,
        "item.set_geometry" => 7,
        _ => return None,
    })
}

/// Parses one edit off the front of `args`, returning it and the arguments after it.
fn parse_edit<'a, 'b>(args: &'a [&'b str]) -> Result<(Edit, &'a [&'b str]), CliError> {
    let Some((&name, rest)) = args.split_first() else {
        return Err(usage("missing edit"));
    };
    let Some(n) = arity(name) else {
        return Err(usage(format!(
            "unknown edit `{name}`; edits are protocol command names such as `scene.create`"
        )));
    };
    if rest.len() < n {
        return Err(usage(format!(
            "`{name}` takes {n} argument{}; try `jstream-cli help`",
            if n == 1 { "" } else { "s" }
        )));
    }
    let (a, mut rest) = rest.split_at(n);
    let edit = match (name, a) {
        ("scene.create", [id, name]) => {
            // An optional trailing `role:<role>`; no edit name has that prefix.
            let role = match rest.split_first() {
                Some((arg, after)) if arg.starts_with("role:") => {
                    rest = after;
                    Some(scene_role(arg)?)
                }
                _ => None,
            };
            Edit::SceneCreate {
                scene_id: SceneId::new(*id),
                name: (*name).to_owned(),
                role,
            }
        }
        ("scene.rename", [id, name]) => Edit::SceneRename {
            scene_id: SceneId::new(*id),
            name: (*name).to_owned(),
        },
        ("scene.delete", [id]) => Edit::SceneDelete {
            scene_id: SceneId::new(*id),
        },
        ("scene.reorder", [id, index]) => Edit::SceneReorder {
            scene_id: SceneId::new(*id),
            index: number(index, "index")?,
        },
        ("scene.set_role", [id, role]) => Edit::SceneSetRole {
            scene_id: SceneId::new(*id),
            role: match *role {
                "scene" => SceneRole::Scene,
                "group" => SceneRole::Group,
                other => {
                    return Err(usage(format!(
                        "`scene.set_role` takes `scene` or `group`, not `{other}`"
                    )));
                }
            },
        },
        ("source.create", [id, name, kind]) => Edit::SourceCreate {
            source_id: SourceId::new(*id),
            name: (*name).to_owned(),
            kind: source_kind(kind)?,
            settings: Default::default(),
            duplicated_from: None,
        },
        ("source.rename", [id, name]) => Edit::SourceRename {
            source_id: SourceId::new(*id),
            name: (*name).to_owned(),
        },
        ("source.duplicate", [id, new_id, name]) => Edit::SourceDuplicate {
            source_id: SourceId::new(*id),
            new_source_id: SourceId::new(*new_id),
            name: (*name).to_owned(),
        },
        ("source.delete", [id]) => Edit::SourceDelete {
            source_id: SourceId::new(*id),
        },
        ("item.add", [scene, item, source]) => Edit::ItemAdd {
            scene_id: SceneId::new(*scene),
            item_id: ItemId::new(*item),
            source_id: SourceId::new(*source),
            transform: None,
            geometry: None,
            opacity: None,
            blend: None,
        },
        ("item.remove", [id]) => Edit::ItemRemove {
            item_id: ItemId::new(*id),
        },
        ("item.set_source", [id, source]) => Edit::ItemSetSource {
            item_id: ItemId::new(*id),
            source_id: SourceId::new(*source),
        },
        ("item.set_opacity", [id, opacity]) => Edit::ItemSetOpacity {
            item_id: ItemId::new(*id),
            scene_id: None,
            opacity: finite(opacity, "opacity")?,
        },
        ("item.set_blend", [id, blend]) => Edit::ItemSetBlend {
            item_id: ItemId::new(*id),
            blend: BlendMode::from_name(blend).ok_or_else(|| {
                let names: Vec<&str> = BlendMode::ALL.iter().map(BlendMode::as_str).collect();
                usage(format!(
                    "`item.set_blend` takes one of {}, not `{blend}`",
                    names.join(", ")
                ))
            })?,
        },
        ("item.reorder", [id, index]) => Edit::ItemReorder {
            item_id: ItemId::new(*id),
            index: number(index, "index")?,
        },
        ("item.move", [id, scene, index]) => Edit::ItemMove {
            item_id: ItemId::new(*id),
            scene_id: SceneId::new(*scene),
            index: number(index, "index")?,
        },
        ("item.set_visible", [id, visible]) => Edit::ItemSetVisible {
            item_id: ItemId::new(*id),
            scene_id: None,
            visible: match *visible {
                "true" => true,
                "false" => false,
                other => {
                    return Err(usage(format!(
                        "`item.set_visible` takes `true` or `false`, not `{other}`"
                    )));
                }
            },
        },
        ("item.set_locked", [id, locked]) => Edit::ItemSetLocked {
            item_id: ItemId::new(*id),
            locked: match *locked {
                "true" => true,
                "false" => false,
                other => {
                    return Err(usage(format!(
                        "`item.set_locked` takes `true` or `false`, not `{other}`"
                    )));
                }
            },
        },
        ("item.set_effects_space", [id, space]) => Edit::ItemSetEffectsSpace {
            item_id: ItemId::new(*id),
            space: match *space {
                "box" => EffectsSpace::Box,
                "canvas" => EffectsSpace::Canvas,
                other => {
                    return Err(usage(format!(
                        "`item.set_effects_space` takes `box` or `canvas`, not `{other}`"
                    )));
                }
            },
        },
        ("item.set_crop", [id, left, top, right, bottom]) => Edit::ItemSetCrop {
            item_id: ItemId::new(*id),
            scene_id: None,
            crop: Crop {
                left: number(left, "left")?,
                top: number(top, "top")?,
                right: number(right, "right")?,
                bottom: number(bottom, "bottom")?,
            },
        },
        ("item.set_transform", [id, x, y, sx, sy, rot]) => Edit::ItemSetTransform {
            item_id: ItemId::new(*id),
            scene_id: None,
            transform: ItemTransform {
                position: vec2(x, y)?,
                scale: vec2(sx, sy)?,
                rotation_deg: finite(rot, "rotation-deg")?,
            },
        },
        ("item.set_geometry", [id, x, y, width, height, rot, fit]) => Edit::ItemSetGeometry {
            item_id: ItemId::new(*id),
            scene_id: None,
            // The 3D fields stay neutral: this command sets the 2D box only, though the
            // engine accepts any 3D it can draw from protocol 0.34.
            geometry: ItemGeometry {
                center: Vec2 {
                    x: finite(x, "center-x")?,
                    y: finite(y, "center-y")?,
                },
                size: Size {
                    width: finite(width, "width")?,
                    height: finite(height, "height")?,
                },
                fit_mode: match *fit {
                    "stretch" => FitMode::Stretch,
                    "fit" => FitMode::Fit,
                    "fill" => FitMode::Fill,
                    other => {
                        return Err(usage(format!(
                            "`item.set_geometry` takes `stretch`, `fit` or `fill`, not `{other}`"
                        )));
                    }
                },
                rotation_deg: finite(rot, "rotation-deg")?,
                tilt_deg: Finite32::ZERO,
                turn_deg: Finite32::ZERO,
                depth_px: Finite32::ZERO,
                perspective_px: None,
                // No flip argument yet: the command sets an unflipped box.
                flip_h: false,
                flip_v: false,
                billboard: false,
                surface: None,
            },
        },
        ("canvas.set_size", [width, height]) => Edit::CanvasSetSize {
            width: number(width, "width")?,
            height: number(height, "height")?,
        },
        ("canvas.set_frame_rate", [fps]) => Edit::CanvasSetFrameRate {
            fps: number(fps, "fps")?,
        },
        ("canvas.set_blending", [blending]) => Edit::CanvasSetBlending {
            blending: Blending::from_name(blending).ok_or_else(|| {
                usage(format!(
                    "`canvas.set_blending` takes srgb or linear, not `{blending}`"
                ))
            })?,
        },
        ("output.create", [id, url]) => Edit::OutputCreate {
            output_id: OutputId::new(*id),
            kind: OutputKind::Rtmp {
                target: rtmp_target(url)?,
            },
        },
        ("output.set_target", [id, url]) => Edit::OutputSetTarget {
            output_id: OutputId::new(*id),
            target: rtmp_target(url)?,
        },
        ("output.set_path", [id, path]) => Edit::OutputSetPath {
            output_id: OutputId::new(*id),
            path: (*path).to_owned(),
        },
        ("output.delete", [id]) => Edit::OutputDelete {
            output_id: OutputId::new(*id),
        },
        ("hotkey.set", [chord, action, id]) => Edit::HotkeySet {
            chord: Chord::new(*chord),
            action: hotkey_action(action, id)?,
        },
        ("hotkey.clear", [chord]) => Edit::HotkeyClear {
            chord: Chord::new(*chord),
            action: None,
        },
        _ => return Err(usage(format!("cannot parse `{name}`"))),
    };
    Ok((edit, rest))
}

/// The action `hotkey.set` binds: one that names a single scene or output. A stream key
/// is never bound, so `output.set_key` is not offered.
fn hotkey_action(name: &str, id: &str) -> Result<Action, CliError> {
    let output_id = || OutputId::new(id);
    Ok(match name {
        "scene.switch" => Action::SceneSwitch {
            scene_id: SceneId::new(id),
            preset_id: None,
            via: Vec::new(),
        },
        "output.start" => Action::OutputStart {
            output_id: output_id(),
        },
        "output.stop" => Action::OutputStop {
            output_id: output_id(),
        },
        "output.toggle" => Action::OutputToggle {
            output_id: output_id(),
        },
        "output.clear_key" => Action::OutputClearKey {
            output_id: output_id(),
        },
        other => {
            return Err(usage(format!(
                "`hotkey.set` binds scene.switch, output.start, output.stop, \
                 output.toggle or output.clear_key, not `{other}`"
            )));
        }
    })
}

fn scene_role(text: &str) -> Result<SceneRole, CliError> {
    match text.strip_prefix("role:") {
        Some("scene") => Ok(SceneRole::Scene),
        Some("group") => Ok(SceneRole::Group),
        _ => Err(usage(format!(
            "scene role `{text}` must be `role:scene` or `role:group`"
        ))),
    }
}

fn source_kind(text: &str) -> Result<SourceKind, CliError> {
    if let Some(kind) = text.strip_prefix("builtin:") {
        Ok(SourceKind::Builtin {
            kind: kind.to_owned(),
        })
    } else if let Some(scene) = text.strip_prefix("scene:") {
        Ok(SourceKind::Scene {
            scene_id: SceneId::new(scene),
        })
    } else {
        Err(usage(format!(
            "source kind `{text}` must be `builtin:<kind>` or `scene:<scene-id>`"
        )))
    }
}

/// An RTMP server URL as an output target. Only generic RTMP(S) targets exist, so the
/// URL is the whole target; the engine validates it. A URL without an `rtmp` or `rtmps`
/// scheme is refused here, which leaves other spellings free for later output kinds.
/// The message doesn't repeat the argument, which may hold a key.
fn rtmp_target(url: &str) -> Result<RtmpTarget, CliError> {
    let scheme = url.split_once("://").map(|(scheme, _)| scheme);
    if !scheme.is_some_and(|s| s.eq_ignore_ascii_case("rtmp") || s.eq_ignore_ascii_case("rtmps")) {
        return Err(usage(
            "an output target must be an `rtmp://` or `rtmps://` server URL",
        ));
    }
    Ok(RtmpTarget::Generic {
        url: url.to_owned(),
    })
}

fn number<T: std::str::FromStr>(text: &str, what: &str) -> Result<T, CliError> {
    text.parse().map_err(|_| {
        usage(format!(
            "`{what}` must be a non-negative integer, not `{text}`"
        ))
    })
}

fn finite(text: &str, what: &str) -> Result<Finite32, CliError> {
    text.parse::<f32>()
        .ok()
        .and_then(Finite32::new)
        .ok_or_else(|| usage(format!("`{what}` must be a finite number, not `{text}`")))
}

fn vec2(x: &str, y: &str) -> Result<Vec2, CliError> {
    Ok(Vec2 {
        x: finite(x, "x")?,
        y: finite(y, "y")?,
    })
}

#[cfg(test)]
mod tests {
    use super::{Command, Connection, Invocation, parse};
    use crate::exit::CliError;
    use jstream_control::protocol::{
        Action, Batch, BlendMode, Chord, Crop, DeviceId, Edit, EffectsSpace, Finite32, FitMode,
        IdempotencyKey, ItemId, OutputId, OutputKind, ProbeStream, Query, Rev, RtmpTarget, SceneId,
        SceneRole, SourceId, SourceKind, TransitionPresetId,
    };

    fn args(line: &[&str]) -> Vec<String> {
        line.iter().map(|s| (*s).to_owned()).collect()
    }

    fn ok(line: &[&str]) -> Invocation {
        parse(&args(line)).expect("parses")
    }

    fn err(line: &[&str]) -> String {
        match parse(&args(line)) {
            Err(CliError::Usage(message)) => message,
            other => panic!("expected a usage error, got {other:?}"),
        }
    }

    #[test]
    fn global_options_and_simple_commands() {
        assert_eq!(
            ok(&["--json", "--mock", "--mock-output", "out_1", "hello"]),
            Invocation {
                json: true,
                connection: Connection::Mock {
                    outputs: vec![OutputId::new("out_1")]
                },
                command: Command::Hello,
            }
        );
        let plain = ok(&["scene", "list"]);
        assert!(!plain.json);
        assert_eq!(
            plain.connection,
            Connection::Remote {
                url: None,
                token_file: None
            }
        );
        assert_eq!(plain.command, Command::Query(Query::SceneList));
        assert_eq!(ok(&["version"]).command, Command::Version);
        assert_eq!(ok(&["help"]).command, Command::Help);
        assert_eq!(ok(&["--help"]).command, Command::Help);
        assert_eq!(ok(&["--mock", "-h", "junk"]).command, Command::Help);
    }

    #[test]
    fn read_commands_map_to_queries() {
        assert_eq!(
            ok(&["state", "get"]).command,
            Command::Query(Query::StateGet)
        );
        assert_eq!(
            ok(&["source", "list"]).command,
            Command::Query(Query::SourceList)
        );
        assert_eq!(
            ok(&["source", "sizes"]).command,
            Command::Query(Query::SourceSizes)
        );
        assert_eq!(
            ok(&["filter", "assets"]).command,
            Command::Query(Query::FilterAssets)
        );
        assert_eq!(
            ok(&["item", "list", "main"]).command,
            Command::Query(Query::ItemList {
                scene_id: SceneId::new("main")
            })
        );
        for wrong in [
            &["item", "list"][..],
            &["item", "list", "a", "b"],
            &["source"],
            &["state"],
        ] {
            assert!(err(wrong).starts_with("wrong arguments for `"), "{wrong:?}");
        }
    }

    #[test]
    fn output_commands_map_to_queries_and_actions() {
        let id = || OutputId::new("o");
        assert_eq!(
            ok(&["output", "status", "o"]).command,
            Command::Query(Query::OutputStatus { output_id: id() })
        );
        assert_eq!(
            ok(&["output", "start", "o"]).command,
            Command::Action(Action::OutputStart { output_id: id() })
        );
        assert_eq!(
            ok(&["output", "stop", "o"]).command,
            Command::Action(Action::OutputStop { output_id: id() })
        );
        assert_eq!(
            ok(&["video", "snapshot"]).command,
            Command::Query(Query::VideoSnapshot)
        );
        assert!(err(&["video"]).starts_with("wrong arguments for `"));
        assert!(err(&["video", "snapshot", "extra"]).starts_with("wrong arguments for `"));
        assert_eq!(
            ok(&["output", "list"]).command,
            Command::Query(Query::OutputList)
        );
        assert_eq!(
            ok(&["output", "clear-key", "o"]).command,
            Command::Action(Action::OutputClearKey { output_id: id() })
        );
        assert_eq!(
            ok(&["scene", "switch", "s"]).command,
            Command::Action(Action::SceneSwitch {
                scene_id: SceneId::new("s"),
                preset_id: None,
                via: Vec::new(),
            })
        );
        assert_eq!(
            ok(&["scene", "switch", "s", "--preset", "fade"]).command,
            Command::Action(Action::SceneSwitch {
                scene_id: SceneId::new("s"),
                preset_id: Some(TransitionPresetId::new("fade")),
                via: Vec::new(),
            })
        );
        assert_eq!(
            ok(&["studio", "set-preview", "s"]).command,
            Command::Action(Action::StudioSetPreview {
                scene_id: SceneId::new("s"),
            })
        );
        assert_eq!(
            ok(&["item", "toggle", "i1"]).command,
            Command::Action(Action::ItemToggle {
                item_id: ItemId::new("i1"),
                scene_id: None,
            })
        );
        assert_eq!(
            ok(&["item", "show", "i1", "--scene", "k"]).command,
            Command::Action(Action::ItemShow {
                item_id: ItemId::new("i1"),
                scene_id: Some(SceneId::new("k")),
            })
        );
        assert_eq!(
            ok(&["item", "hide", "i1"]).command,
            Command::Action(Action::ItemHide {
                item_id: ItemId::new("i1"),
                scene_id: None,
            })
        );
        assert!(err(&["item", "hide", "i1", "k"]).starts_with("wrong arguments for `"));
        assert_eq!(
            ok(&["studio", "get"]).command,
            Command::Query(Query::StudioGet)
        );
        assert!(err(&["studio"]).starts_with("wrong arguments for `"));
        assert_eq!(ok(&["pair"]).command, Command::Action(Action::PairingStart));
        assert!(err(&["pair", "now"]).starts_with("wrong arguments for `"));
        assert_eq!(
            ok(&["device", "list"]).command,
            Command::Query(Query::DeviceList)
        );
        assert_eq!(
            ok(&["device", "revoke", "dev_1"]).command,
            Command::Action(Action::DeviceRevoke {
                device_id: DeviceId::new("dev_1")
            })
        );
        assert!(err(&["device"]).starts_with("wrong arguments for `"));
        assert_eq!(
            ok(&["capture", "targets"]).command,
            Command::Query(Query::CaptureTargets)
        );
        assert_eq!(
            ok(&["font", "list"]).command,
            Command::Query(Query::FontList)
        );
        assert_eq!(
            ok(&["profile", "get"]).command,
            Command::Query(Query::ProfileGet {
                seconds: None,
                top: None
            })
        );
        assert_eq!(
            ok(&["profile", "get", "10"]).command,
            Command::Query(Query::ProfileGet {
                seconds: Some(10),
                top: None
            })
        );
        assert!(err(&["profile", "get", "ten"]).contains("seconds"));
        let probe = |frames| {
            Command::Query(Query::QualityProbe {
                stream: ProbeStream::Output {
                    output_id: OutputId::new("rec"),
                },
                frames,
            })
        };
        assert_eq!(ok(&["quality", "probe", "rec"]).command, probe(None));
        assert_eq!(
            ok(&["quality", "probe", "rec", "5"]).command,
            probe(Some(5))
        );
        assert!(err(&["quality", "probe", "rec", "five"]).contains("frames"));
    }

    #[test]
    fn collection_commands_map_to_the_project_calls() {
        assert_eq!(
            ok(&["collection", "info"]).command,
            Command::Query(Query::CollectionInfo)
        );
        assert_eq!(
            ok(&["collection", "open", "/p/show.json"]).command,
            Command::Action(Action::CollectionOpen {
                path: "/p/show.json".into(),
                discard_unsaved: false,
            })
        );
        assert_eq!(
            ok(&["collection", "open", "/p/show.json", "--discard-unsaved"]).command,
            Command::Action(Action::CollectionOpen {
                path: "/p/show.json".into(),
                discard_unsaved: true,
            })
        );
        assert_eq!(
            ok(&["collection", "new", "/p/new.json"]).command,
            Command::Action(Action::CollectionNew {
                path: "/p/new.json".into(),
                discard_unsaved: false,
            })
        );
        assert_eq!(
            ok(&["collection", "save"]).command,
            Command::Action(Action::CollectionSave)
        );
        assert_eq!(
            ok(&["collection", "revert"]).command,
            Command::Action(Action::CollectionRevert)
        );
        assert!(err(&["collection", "new", "/p/n.json", "--force"]).contains("--discard-unsaved"));
        assert_eq!(
            ok(&["collection", "save-as", "/p/copy.json"]).command,
            Command::Action(Action::CollectionSaveAs {
                path: "/p/copy.json".into()
            })
        );
        assert!(
            err(&["collection", "save-as", "/p/c.json", "--force"]).contains("wrong arguments")
        );
        assert!(err(&["collection", "open"]).contains("wrong arguments"));
    }

    #[test]
    fn set_key_takes_a_key_file_and_never_the_key() {
        assert_eq!(
            ok(&["output", "set-key", "o"]).command,
            Command::SetKey {
                output_id: OutputId::new("o"),
                key_file: None,
            }
        );
        assert_eq!(
            ok(&["output", "set-key", "o", "--key-file", "/k"]).command,
            Command::SetKey {
                output_id: OutputId::new("o"),
                key_file: Some("/k".into()),
            }
        );
        assert_eq!(
            err(&["output", "set-key", "o", "--key-file"]),
            "`--key-file` needs a path"
        );
        for line in [
            &["output", "set-key", "o", "hunter2-key"][..],
            &["output", "set-key", "o", "--key", "hunter2-key"],
            &["output", "set-key", "o", "--key-file", "/k", "hunter2-key"],
        ] {
            let message = err(line);
            assert!(!message.contains("hunter2"), "{message}");
            assert!(message.contains("never from the command line"), "{message}");
        }
        assert!(err(&["output", "set-key"]).starts_with("wrong arguments for `"));
    }

    #[test]
    fn output_edits_take_an_rtmp_server_url() {
        let target = |url: &str| RtmpTarget::Generic { url: url.into() };
        let line = [
            "edit",
            "output.create",
            "yt",
            "rtmp://a.rtmp.youtube.com/live2",
            "output.set_target",
            "yt",
            "RTMPS://a.rtmps.youtube.com:443/live2",
            "output.delete",
            "yt",
        ];
        let Command::Edit(batch) = ok(&line).command else {
            panic!("not an edit");
        };
        assert_eq!(
            batch.edits,
            [
                Edit::OutputCreate {
                    output_id: OutputId::new("yt"),
                    kind: OutputKind::Rtmp {
                        target: target("rtmp://a.rtmp.youtube.com/live2"),
                    },
                },
                Edit::OutputSetTarget {
                    output_id: OutputId::new("yt"),
                    target: target("RTMPS://a.rtmps.youtube.com:443/live2"),
                },
                Edit::OutputDelete {
                    output_id: OutputId::new("yt"),
                },
            ]
        );
        for url in ["a.rtmp.youtube.com/live2", "srt://host/hunter2", "hunter2"] {
            let message = err(&["edit", "output.create", "o", url]);
            assert_eq!(
                message,
                "an output target must be an `rtmp://` or `rtmps://` server URL"
            );
        }
        assert_eq!(
            err(&["edit", "output.set_target", "o"]),
            "`output.set_target` takes 2 arguments; try `jstream-cli help`"
        );
    }

    /// #1072: a recording's file changes with `output.set_path`.
    #[test]
    fn output_set_path_takes_a_file_path() {
        let Command::Edit(batch) =
            ok(&["edit", "output.set_path", "rec", "/home/me/take2.mp4"]).command
        else {
            panic!("not an edit");
        };
        assert_eq!(
            batch.edits,
            [Edit::OutputSetPath {
                output_id: OutputId::new("rec"),
                path: "/home/me/take2.mp4".into(),
            }]
        );
        assert_eq!(
            err(&["edit", "output.set_path", "rec"]),
            "`output.set_path` takes 2 arguments; try `jstream-cli help`"
        );
    }

    #[test]
    fn scene_create_takes_an_optional_role() {
        let Command::Edit(batch) = ok(&[
            "edit",
            "scene.create",
            "g",
            "Lower third",
            "role:group",
            "scene.create",
            "s",
            "Main",
            "scene.delete",
            "x",
        ])
        .command
        else {
            panic!("not an edit");
        };
        assert_eq!(
            batch.edits,
            vec![
                Edit::SceneCreate {
                    scene_id: SceneId::new("g"),
                    name: "Lower third".into(),
                    role: Some(SceneRole::Group),
                },
                Edit::SceneCreate {
                    scene_id: SceneId::new("s"),
                    name: "Main".into(),
                    role: None,
                },
                Edit::SceneDelete {
                    scene_id: SceneId::new("x"),
                },
            ]
        );
        assert_eq!(
            err(&["edit", "scene.create", "s", "Main", "role:folder"]),
            "scene role `role:folder` must be `role:scene` or `role:group`"
        );
    }

    #[test]
    fn edits_parse_in_sequence_into_one_batch() {
        let line = [
            "edit",
            "--expected-rev",
            "4",
            "--idempotency-key",
            "k1",
            "scene.create",
            "s1",
            "Main scene",
            "source.create",
            "cam",
            "Camera",
            "builtin:webcam",
            "source.create",
            "nest",
            "Nested",
            "scene:s1",
            "item.add",
            "s1",
            "i1",
            "cam",
            "item.set_visible",
            "i1",
            "false",
            "item.set_crop",
            "i1",
            "1",
            "2",
            "3",
            "4",
            "item.reorder",
            "i1",
            "0",
        ];
        let Command::Edit(batch) = ok(&line).command else {
            panic!("not an edit");
        };
        assert_eq!(
            batch,
            Batch {
                edits: vec![
                    Edit::SceneCreate {
                        scene_id: SceneId::new("s1"),
                        name: "Main scene".into(),
                        role: None,
                    },
                    Edit::SourceCreate {
                        source_id: SourceId::new("cam"),
                        name: "Camera".into(),
                        kind: SourceKind::Builtin {
                            kind: "webcam".into()
                        },
                        settings: Default::default(),
                        duplicated_from: None,
                    },
                    Edit::SourceCreate {
                        source_id: SourceId::new("nest"),
                        name: "Nested".into(),
                        kind: SourceKind::Scene {
                            scene_id: SceneId::new("s1")
                        },
                        settings: Default::default(),
                        duplicated_from: None,
                    },
                    Edit::ItemAdd {
                        scene_id: SceneId::new("s1"),
                        item_id: ItemId::new("i1"),
                        source_id: SourceId::new("cam"),
                        transform: None,
                        geometry: None,
                        opacity: None,
                        blend: None,
                    },
                    Edit::ItemSetVisible {
                        item_id: ItemId::new("i1"),
                        scene_id: None,
                        visible: false,
                    },
                    Edit::ItemSetCrop {
                        item_id: ItemId::new("i1"),
                        scene_id: None,
                        crop: Crop {
                            left: 1,
                            top: 2,
                            right: 3,
                            bottom: 4
                        },
                    },
                    Edit::ItemReorder {
                        item_id: ItemId::new("i1"),
                        index: 0,
                    },
                ],
                expected_rev: Some(Rev(4)),
                idempotency_key: Some(IdempotencyKey::new("k1")),
                ends_gesture: None,
            }
        );
    }

    #[test]
    fn every_edit_name_parses() {
        let line = [
            "edit",
            "scene.rename",
            "s",
            "N",
            "scene.delete",
            "s",
            "scene.reorder",
            "s",
            "1",
            "source.duplicate",
            "a",
            "b",
            "B",
            "source.delete",
            "a",
            "item.remove",
            "i",
            "item.set_transform",
            "i",
            "10",
            "-5.5",
            "1",
            "2",
            "90",
            "scene.set_role",
            "s",
            "group",
            "item.move",
            "i",
            "s",
            "0",
            "item.set_geometry",
            "i",
            "960",
            "540",
            "1920",
            "1080",
            "0",
            "stretch",
            "canvas.set_size",
            "1280",
            "720",
            "item.set_source",
            "i",
            "b",
            "item.set_opacity",
            "i",
            "0.5",
            "item.set_blend",
            "i",
            "screen",
            "hotkey.set",
            "Ctrl+Digit1",
            "scene.switch",
            "s",
            "hotkey.clear",
            "F1",
        ];
        let Command::Edit(batch) = ok(&line).command else {
            panic!("not an edit");
        };
        assert_eq!(
            batch.edits[11],
            Edit::ItemSetSource {
                item_id: ItemId::new("i"),
                source_id: SourceId::new("b"),
            }
        );
        assert_eq!(
            batch.edits[12..14],
            [
                Edit::ItemSetOpacity {
                    item_id: ItemId::new("i"),
                    scene_id: None,
                    opacity: Finite32::new(0.5).expect("finite"),
                },
                // The CLI sends any mode; the engine refuses the ones it doesn't draw.
                Edit::ItemSetBlend {
                    item_id: ItemId::new("i"),
                    blend: BlendMode::Screen,
                },
            ]
        );
        assert_eq!(
            batch.edits[14],
            Edit::HotkeySet {
                chord: Chord::new("Ctrl+Digit1"),
                action: Action::SceneSwitch {
                    scene_id: SceneId::new("s"),
                    preset_id: None,
                    via: Vec::new(),
                },
            }
        );
        let names: Vec<&str> = batch.edits.iter().map(Edit::name).collect();
        assert_eq!(
            names,
            [
                "scene.rename",
                "scene.delete",
                "scene.reorder",
                "source.duplicate",
                "source.delete",
                "item.remove",
                "item.set_transform",
                "scene.set_role",
                "item.move",
                "item.set_geometry",
                "canvas.set_size",
                "item.set_source",
                "item.set_opacity",
                "item.set_blend",
                "hotkey.set",
                "hotkey.clear",
            ]
        );
        assert_eq!(
            batch.edits[7],
            Edit::SceneSetRole {
                scene_id: SceneId::new("s"),
                role: SceneRole::Group,
            }
        );
        assert_eq!(
            batch.edits[8],
            Edit::ItemMove {
                item_id: ItemId::new("i"),
                scene_id: SceneId::new("s"),
                index: 0,
            }
        );
        let Edit::ItemSetGeometry {
            scene_id: None,
            geometry,
            ..
        } = batch.edits[9]
        else {
            panic!("not a geometry edit: {:?}", batch.edits[9]);
        };
        assert_eq!(geometry.size.width.get(), 1920.0);
        assert_eq!(geometry.fit_mode, FitMode::Stretch);
        assert!(geometry.is_neutral_3d());
        assert_eq!(
            batch.edits[10],
            Edit::CanvasSetSize {
                width: 1280,
                height: 720,
            }
        );
        assert_eq!(batch.expected_rev, None);
        assert_eq!(batch.idempotency_key, None);
    }

    #[test]
    fn json_is_found_where_parse_finds_it() {
        use super::json_requested;
        let yes = |line: &[&str]| {
            assert!(json_requested(&args(line)), "{line:?}");
            assert!(parse(&args(line)).map_or(true, |inv| inv.json), "{line:?}");
        };
        yes(&["--json", "hello"]);
        // Regression (review round 1, B1): `--mock-output`'s value is not a command.
        yes(&[
            "--mock",
            "--mock-output",
            "out_1",
            "--json",
            "output",
            "stop",
            "out_1",
        ]);
        yes(&["--mock", "--mock-output", "out_1", "--json", "scene"]);
        let no = |line: &[&str]| assert!(!json_requested(&args(line)), "{line:?}");
        no(&["hello", "--json"]);
        no(&["--mock-output", "--json", "hello"]);
        no(&["--verbose", "--json", "hello"]);
        no(&["--help", "--json"]);
        yes(&[
            "--url",
            "ws://127.0.0.1:1",
            "--token-file",
            "t",
            "--json",
            "hello",
        ]);
        no(&["--url", "--json", "hello"]);
    }

    #[test]
    fn remote_options_name_the_engine_and_token() {
        assert_eq!(
            ok(&[
                "--url",
                "ws://127.0.0.1:4455",
                "--token-file",
                "/t",
                "hello"
            ])
            .connection,
            Connection::Remote {
                url: Some("ws://127.0.0.1:4455".into()),
                token_file: Some("/t".into()),
            }
        );
        assert!(err(&["--url"]).contains("`--url` needs a value"));
        assert!(err(&["--token-file", "a", "--token-file", "b", "hello"]).contains("twice"));
        assert!(err(&["--mock", "--url", "ws://x:1", "hello"]).contains("can't be combined"));
    }

    #[test]
    fn mcp_takes_the_connection_options_and_no_arguments() {
        assert_eq!(
            ok(&["--url", "ws://127.0.0.1:4455", "--token-file", "/t", "mcp"]),
            Invocation {
                json: false,
                connection: Connection::Remote {
                    url: Some("ws://127.0.0.1:4455".into()),
                    token_file: Some("/t".into()),
                },
                command: Command::Mcp { compact: false },
            }
        );
        assert_eq!(
            ok(&["--mock", "--mock-output", "o", "mcp"]),
            Invocation {
                json: false,
                connection: Connection::Mock {
                    outputs: vec![OutputId::new("o")]
                },
                command: Command::Mcp { compact: false },
            }
        );
        assert_eq!(
            ok(&["--mock", "mcp", "--tools", "compact"]).command,
            Command::Mcp { compact: true }
        );
        assert_eq!(
            err(&["mcp", "--tools", "tiny"]),
            "wrong arguments for `mcp`; try `jstream-cli help`"
        );
        assert_eq!(
            err(&["mcp", "--stdio"]),
            "wrong arguments for `mcp`; try `jstream-cli help`"
        );
    }

    #[test]
    fn events_takes_an_optional_count() {
        assert_eq!(ok(&["events"]).command, Command::Events { count: None });
        assert_eq!(
            ok(&["events", "--count", "3"]).command,
            Command::Events { count: Some(3) }
        );
    }

    #[test]
    fn bench_needs_an_out_dir_and_takes_its_options() {
        use crate::bench::{BenchOptions, Scenario};
        assert_eq!(
            ok(&["bench", "--out", "runs"]).command,
            Command::Bench(BenchOptions {
                scenarios: Scenario::ALL.to_vec(),
                seconds: 20,
                switch_ms: 4000,
                preset: "fade".into(),
                out: "runs".into(),
                gates: None,
                media: None,
            })
        );
        assert_eq!(
            ok(&[
                "bench",
                "--scenario",
                "layered",
                "--seconds",
                "30",
                "--switch-every",
                "2500",
                "--preset",
                "cut",
                "--gates",
                "g.json",
                "--media",
                "/clips/loop.mp4",
                "--out",
                "o",
            ])
            .command,
            Command::Bench(BenchOptions {
                scenarios: vec![Scenario::Layered],
                seconds: 30,
                switch_ms: 2500,
                preset: "cut".into(),
                out: "o".into(),
                gates: Some("g.json".into()),
                media: Some("/clips/loop.mp4".into()),
            })
        );
        assert_eq!(err(&["bench"]), "`bench` needs `--out <dir>`");
        assert_eq!(
            err(&["bench", "--out", "o", "--seconds", "61"]),
            "`--seconds` is 5 to 60"
        );
        assert_eq!(
            err(&["bench", "--out", "o", "--scenario", "tv"]),
            "unknown scenario `tv`: basic, layered, small_2d, media, browser, display, webcam or all"
        );
        assert_eq!(err(&["bench", "--out"]), "unexpected `--out` after `bench`");
    }

    #[test]
    fn mistakes_are_usage_errors_that_say_what_is_wrong() {
        assert_eq!(err(&[]), "missing command; try `jstream-cli help`");
        assert_eq!(err(&["--verbose", "hello"]), "unknown option `--verbose`");
        assert_eq!(
            err(&["--mock-output"]),
            "`--mock-output` needs an output ID"
        );
        assert_eq!(
            err(&["--mock-output", "o", "hello"]),
            "`--mock-output` needs `--mock`"
        );
        assert_eq!(
            err(&["frobnicate"]),
            "unknown command `frobnicate`; try `jstream-cli help`"
        );
        assert_eq!(
            err(&["scene", "explode"]),
            "wrong arguments for `scene`; try `jstream-cli help`"
        );
        assert_eq!(
            err(&["edit"]),
            "`edit` needs at least one edit; try `jstream-cli help`"
        );
        assert_eq!(
            err(&["edit", "--expected-rev"]),
            "`--expected-rev` needs a value"
        );
        assert_eq!(
            err(&["edit", "--expected-rev", "-1", "scene.delete", "s"]),
            "`--expected-rev` must be a non-negative integer, not `-1`"
        );
        assert_eq!(
            err(&["edit", "scene.explode", "s"]),
            "unknown edit `scene.explode`; edits are protocol command names such as `scene.create`"
        );
        assert_eq!(
            err(&["edit", "scene.create", "s"]),
            "`scene.create` takes 2 arguments; try `jstream-cli help`"
        );
        assert_eq!(
            err(&["edit", "hotkey.set", "F1", "output.set_key", "o"]),
            "`hotkey.set` binds scene.switch, output.start, output.stop, output.toggle or \
             output.clear_key, not `output.set_key`"
        );
        assert_eq!(
            err(&["edit", "item.set_visible", "i", "yes"]),
            "`item.set_visible` takes `true` or `false`, not `yes`"
        );
        assert_eq!(
            err(&["edit", "item.set_locked", "i", "on"]),
            "`item.set_locked` takes `true` or `false`, not `on`"
        );
        let Command::Edit(batch) = ok(&["edit", "item.set_locked", "i", "true"]).command else {
            panic!("not an edit");
        };
        assert_eq!(
            batch.edits,
            [Edit::ItemSetLocked {
                item_id: ItemId::new("i"),
                locked: true,
            }]
        );
        assert_eq!(
            err(&["edit", "item.set_effects_space", "i", "world"]),
            "`item.set_effects_space` takes `box` or `canvas`, not `world`"
        );
        let Command::Edit(batch) = ok(&["edit", "item.set_effects_space", "i", "canvas"]).command
        else {
            panic!("not an edit");
        };
        assert_eq!(
            batch.edits,
            [Edit::ItemSetEffectsSpace {
                item_id: ItemId::new("i"),
                space: EffectsSpace::Canvas,
            }]
        );
        assert_eq!(
            err(&["edit", "source.create", "a", "A", "webcam"]),
            "source kind `webcam` must be `builtin:<kind>` or `scene:<scene-id>`"
        );
        assert_eq!(
            err(&["edit", "item.set_transform", "i", "inf", "0", "1", "1", "0"]),
            "`x` must be a finite number, not `inf`"
        );
        assert_eq!(
            err(&["edit", "item.set_blend", "i", "dissolve"]),
            "`item.set_blend` takes one of normal, additive, multiply, screen, overlay, \
             darken, lighten, difference, exclusion, not `dissolve`"
        );
        assert_eq!(
            err(&["edit", "scene.set_role", "s", "folder"]),
            "`scene.set_role` takes `scene` or `group`, not `folder`"
        );
        assert_eq!(
            err(&[
                "edit",
                "item.set_geometry",
                "i",
                "0",
                "0",
                "1",
                "1",
                "0",
                "zoom"
            ]),
            "`item.set_geometry` takes `stretch`, `fit` or `fill`, not `zoom`"
        );
        assert_eq!(
            err(&[
                "edit",
                "item.set_geometry",
                "i",
                "0",
                "NaN",
                "1",
                "1",
                "0",
                "fit"
            ]),
            "`center-y` must be a finite number, not `NaN`"
        );
        assert_eq!(
            err(&["edit", "item.move", "i", "s", "-1"]),
            "`index` must be a non-negative integer, not `-1`"
        );
        assert_eq!(
            err(&["edit", "canvas.set_size", "1920", "1080.5"]),
            "`height` must be a non-negative integer, not `1080.5`"
        );
        assert_eq!(
            err(&["events", "--count", "many"]),
            "`--count` must be a non-negative integer, not `many`"
        );
        assert_eq!(
            err(&["events", "--follow"]),
            "unexpected `--follow` after `events`"
        );
    }
}
