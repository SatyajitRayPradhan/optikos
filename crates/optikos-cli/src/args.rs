//! Command-line argument parser and command definitions for the `optikos` CLI.
//!
//! Defines the strongly typed [`Command`] representation, default runtime constants,
//! usage help text, and parsing routines translating raw process arguments into
//! structured execution parameters for snapshot, query, action, watch, daemon, and
//! MCP subcommands.

use optikos_core::action::{
    Action, ActionOptions, DEFAULT_MAX_SCROLL_PAGES, KeyCode, ModifierMask, MouseButton,
    ScrollAmount, ScrollDirection, SettlePolicy, TextEntryMode,
};
use optikos_core::codec::{FormatOptions, OutputFormat};
use optikos_core::error::{OptikosError, OptikosResult};
use optikos_core::event::EventFilter;
use optikos_core::geometry::Point;
use optikos_core::node::ToggleState;
use optikos_core::query::{NodeTarget, SelectorQuery};
use optikos_core::snapshot::{CaptureScope, SnapshotOptions};

/// Default TCP socket address (`"127.0.0.1:3777"`) bound by the MCP Server-Sent Events
/// (SSE) server when invoking `optikos mcp --sse` without an explicit `--bind` flag.
pub const DEFAULT_MCP_SSE_BIND: &str = "127.0.0.1:3777";

/// Default idle shutdown timeout, in seconds, for the background `optikos daemon` process.
///
/// A value of `0` disables automatic idle termination so the daemon stays alive until
/// explicitly stopped.
pub const DEFAULT_DAEMON_IDLE_TIMEOUT_SEC: u64 = 0;

/// Represents a parsed top-level `optikos` CLI subcommand along with its validated options.
///
/// Returned by [`parse_cli_args`] and consumed by the main dispatcher to route execution
/// either directly to the local platform driver or through a running background daemon.
///
/// # Variants
/// - `Help`: Prints CLI usage text and exits.
/// - `Version`: Prints the CLI and core library versions and exits.
/// - `Doctor`: Audits OS accessibility permissions, bus/COM readiness, and display DPI,
///   optionally serialized as JSON.
/// - `Daemon`: Runs the persistent local IPC daemon using an optional socket/pipe override
///   and idle shutdown timeout in seconds (`0` disables auto-exit).
/// - `Snapshot`: Captures and encodes a semantic UI tree for the given scope using the
///   specified capture and formatting options, with support for binary frames, incremental
///   daemon deltas, file output, and daemon forwarding.
/// - `Query`: Evaluates a [`SelectorQuery`] expression against the live UI tree within the
///   specified scope, returning human-readable matches or JSON.
/// - `Act`: Executes a deterministic [`Action`] using the configured [`ActionOptions`],
///   reporting the outcome as text or JSON.
/// - `Watch`: Subscribes to OS accessibility events matching an [`EventFilter`], optionally
///   capped at `max_events`.
/// - `Mcp`: Launches the Model Context Protocol (MCP) JSON-RPC 2.0 server over `stdio` or
///   HTTP Server-Sent Events (`sse`) bound to `bind`.
#[derive(Debug, Clone)]
pub enum Command {
    Help,
    Version,
    Doctor {
        json: bool,
    },
    Daemon {
        socket: Option<String>,
        idle_timeout_sec: u64,
    },
    Snapshot {
        scope: CaptureScope,
        snap_opts: SnapshotOptions,
        fmt_opts: FormatOptions,
        binary: bool,
        delta: bool,
        out_path: Option<String>,
        use_daemon: bool,
        socket: Option<String>,
    },
    Query {
        scope: CaptureScope,
        query: SelectorQuery,
        snap_opts: SnapshotOptions,
        json: bool,
        use_daemon: bool,
        socket: Option<String>,
    },
    Act {
        action: Action,
        act_opts: ActionOptions,
        json: bool,
        use_daemon: bool,
        socket: Option<String>,
    },
    Watch {
        filter: EventFilter,
        max_events: Option<usize>,
        use_daemon: bool,
        socket: Option<String>,
    },
    Mcp {
        sse: bool,
        bind: String,
    },
}

/// Static usage and help manual printed by `optikos --help`, `-h`, or when invoked with
/// no arguments.
///
/// Documents all top-level commands, daemon/common flags, output formatting options, and
/// supported `act` verb signatures.
pub const HELP_TEXT: &str = "\
optikos - Cross-OS deterministic UI perception and actuation engine

USAGE:
    optikos <COMMAND> [OPTIONS]

COMMANDS:
    doctor      Check OS accessibility permissions, COM/bus readiness, and display DPI
    daemon      Run the persistent local IPC daemon (Named Pipe / 0600 Unix socket)
    snapshot    Capture and render the semantic UI tree for a window or desktop
    query       Evaluate a SelectorQuery expression against the live UI tree
    act         Execute a deterministic UI action (click, set-text, toggle, key, etc.)
    watch       Stream real-time OS accessibility events as JSONL
    mcp         Run the Model Context Protocol (MCP) JSON-RPC 2.0 server (stdio or --sse)

DAEMON & COMMON OPTIONS:
    --daemon                Route command through a running `optikos daemon` instance
    --socket <PATH>         Override local IPC socket / Named Pipe path
    --idle-timeout <SEC>    Daemon auto-exit timeout in seconds (default: 0 = never)
    --scope <active|desktop|pid:<N>|hwnd:<HEX>|title:<TEXT>|ref:<N>|hash:<HEX>>
    --format <dsl|json|json-pretty|binary>
    --binary                Emit versioned OPTK binary wire frame (MessagePack + CRC32)
    --delta                 Emit incremental delta against cached daemon baseline
    --max-depth <N>         Maximum tree traversal depth (default: 32)
    --max-nodes <N>         Maximum emitted nodes (default: 2500)
    --timeout-ms <N>        Wall-clock capture budget in milliseconds (default: 1500)
    --max-tokens <N>        Approximate output token ceiling (~4 chars/token)
    --interactive-only      Prune static read-only labels and headings
    --include-offscreen     Include elements clipped outside scroll viewports
    --include-hidden        Include minimized or cloaked windows
    --include-hashes        Include #stable_hash suffixes in CompactDsl output
    --no-bounds             Omit (x,y,w,h) bounding boxes in CompactDsl output
    --raw-meta              Include native OS automation_id/class_name metadata
    --out <PATH>            Write snapshot output to a file instead of stdout
    --json                  Emit structured JSON output
    --sse                   Serve MCP over HTTP Server-Sent Events instead of stdio
    --bind <HOST:PORT>      Bind address for `mcp --sse` (default: 127.0.0.1:3777)
    -h, --help              Print help information
    -V, --version           Print version information

ACT VERBS:
    optikos act click <target> [--hardware] [--semantic-only] [--restore-cursor] [--scroll-to-find]
    optikos act double-click <target>
    optikos act right-click <target>
    optikos act set-text <target> <text> [--append] [--mode <auto|semantic|keys|paste>]
    optikos act clear-text <target>
    optikos act toggle <target> [--state <on|off|indeterminate>]
    optikos act select <target>
    optikos act expand <target>
    optikos act collapse <target>
    optikos act scroll-into-view <target>
    optikos act realize-item <target>
    optikos act focus <target>
    optikos act scroll <up|down|left|right> [--target <target>] [--amount <page|line|px:N>]
    optikos act set-range <target> <value>
    optikos act key <key_or_chord> [--target <target>]
    optikos act click-at <x> <y> [--button <left|right|middle>] [--count <1|2>]
    optikos act drag <source_target> <dest_target>
    optikos act activate-window <window_id_hex_or_dec>
    optikos act minimize-window <window_id_hex_or_dec>
    optikos act maximize-window <window_id_hex_or_dec>
    optikos act restore-window <window_id_hex_or_dec>
    optikos act close-window <window_id_hex_or_dec>
";

/// Parses an iterator of raw command-line arguments into a strongly typed [`Command`].
///
/// Skips the leading executable name (index `0`). When no additional arguments are
/// supplied, defaults to [`Command::Help`]. Otherwise, matches the first subcommand
/// token (`-h`/`--help`/`help`, `-V`/`--version`/`version`, `doctor`, `daemon`,
/// `snapshot`, `query`, `act`, `watch`, or `mcp`) and delegates the remaining slice to
/// the corresponding subcommand parser.
///
/// # Inputs
/// - `args`: Any iterator yielding `String` arguments, typically from [`std::env::args`],
///   where the first item is assumed to be the binary path or program name.
///
/// # Returns
/// - `Ok(Command)` containing the validated subcommand variant and its parsed options.
///
/// # Errors
/// - Returns [`OptikosError::InvalidArgument`] if the subcommand name is unrecognized
///   or if the delegated subcommand parser rejects its arguments.
pub fn parse_cli_args<I>(args: I) -> OptikosResult<Command>
where
    I: IntoIterator<Item = String>,
{
    let raw: Vec<String> = args.into_iter().skip(1).collect();
    if raw.is_empty() {
        return Ok(Command::Help);
    }

    match raw[0].as_str() {
        "-h" | "--help" | "help" => Ok(Command::Help),
        "-V" | "--version" | "version" => Ok(Command::Version),
        "doctor" => parse_doctor(&raw[1..]),
        "daemon" => parse_daemon(&raw[1..]),
        "snapshot" => parse_snapshot(&raw[1..]),
        "query" => parse_query(&raw[1..]),
        "act" => parse_act(&raw[1..]),
        "watch" => parse_watch(&raw[1..]),
        "mcp" => parse_mcp(&raw[1..]),
        other => Err(OptikosError::InvalidArgument(format!(
            "unknown subcommand '{other}' (run `optikos --help`)"
        ))),
    }
}

/// Parses flags for the `doctor` subcommand into a [`Command::Doctor`] or [`Command::Help`].
///
/// Iterates through the remaining argument slice and recognizes `--json` or `--verbose`
/// (both enabling structured JSON output), as well as `-h` and `--help` (short-circuiting
/// to [`Command::Help`]).
///
/// # Inputs
/// - `args`: Slice of argument tokens following the `doctor` subcommand.
///
/// # Returns
/// - `Ok(Command::Doctor { json })` when all flags are valid, with `json` set to `true`
///   if `--json` or `--verbose` was supplied.
/// - `Ok(Command::Help)` if `-h` or `--help` is encountered.
///
/// # Errors
/// - Returns [`OptikosError::InvalidArgument`] if an unrecognized flag is present.
fn parse_doctor(args: &[String]) -> OptikosResult<Command> {
    let mut json = false;
    for arg in args {
        match arg.as_str() {
            "--json" | "--verbose" => json = true,
            "-h" | "--help" => return Ok(Command::Help),
            other => {
                return Err(OptikosError::InvalidArgument(format!(
                    "unknown flag '{other}' for `doctor`"
                )));
            }
        }
    }
    Ok(Command::Doctor { json })
}

/// Parses flags for the `daemon` subcommand into a [`Command::Daemon`] or [`Command::Help`].
///
/// Iterates through the argument slice and recognizes `--socket <PATH>` to override the
/// default local IPC socket or named pipe path, `--idle-timeout <SEC>` to configure
/// automatic shutdown after inactivity (defaulting to [`DEFAULT_DAEMON_IDLE_TIMEOUT_SEC`]),
/// and `-h` / `--help` to short-circuit to [`Command::Help`].
///
/// # Inputs
/// - `args`: Slice of argument tokens following the `daemon` subcommand.
///
/// # Returns
/// - `Ok(Command::Daemon { socket, idle_timeout_sec })` containing the optional IPC path
///   override and the validated idle timeout in seconds.
/// - `Ok(Command::Help)` if `-h` or `--help` is encountered.
///
/// # Errors
/// - Returns [`OptikosError::InvalidArgument`] if an unrecognized option is supplied, if
///   `--socket` or `--idle-timeout` is missing its required value, or if the idle timeout
///   cannot be parsed as a valid `u64`.
fn parse_daemon(args: &[String]) -> OptikosResult<Command> {
    let mut socket = None;
    let mut idle_timeout_sec = DEFAULT_DAEMON_IDLE_TIMEOUT_SEC;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => return Ok(Command::Help),
            "--socket" => {
                i += 1;
                socket = Some(require_value(args, i, "--socket")?.to_owned());
            }
            "--idle-timeout" => {
                i += 1;
                idle_timeout_sec = parse_u64(
                    require_value(args, i, "--idle-timeout")?,
                    "--idle-timeout",
                )?;
            }
            other => {
                return Err(OptikosError::InvalidArgument(format!(
                    "unknown option '{other}' for `daemon`"
                )));
            }
        }
        i += 1;
    }

    Ok(Command::Daemon {
        socket,
        idle_timeout_sec,
    })
}

/// Parses flags for the `mcp` subcommand into a [`Command::Mcp`] or [`Command::Help`].
///
/// Iterates through the argument slice to select the Model Context Protocol (MCP)
/// transport mode (`--stdio` default or `--sse`) and optional bind address (`--bind`).
/// Specifying `--bind <HOST:PORT>` automatically enables SSE mode. Short-circuits to
/// [`Command::Help`] if `-h` or `--help` is encountered.
///
/// # Inputs
/// - `args`: Slice of argument tokens following the `mcp` subcommand.
///
/// # Returns
/// - `Ok(Command::Mcp { sse, bind })` with `sse` indicating whether HTTP Server-Sent Events
///   is enabled and `bind` defaulting to [`DEFAULT_MCP_SSE_BIND`].
/// - `Ok(Command::Help)` if `-h` or `--help` is encountered.
///
/// # Errors
/// - Returns [`OptikosError::InvalidArgument`] if an unrecognized option is supplied or if
///   `--bind` is missing its required address value.
fn parse_mcp(args: &[String]) -> OptikosResult<Command> {
    let mut sse = false;
    let mut bind = DEFAULT_MCP_SSE_BIND.to_owned();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => return Ok(Command::Help),
            "--sse" => sse = true,
            "--stdio" => sse = false,
            "--bind" => {
                i += 1;
                bind = require_value(args, i, "--bind")?.to_owned();
                sse = true;
            }
            other => {
                return Err(OptikosError::InvalidArgument(format!(
                    "unknown option '{other}' for `mcp`"
                )));
            }
        }
        i += 1;
    }

    Ok(Command::Mcp { sse, bind })
}

/// Parses flags for the `snapshot` subcommand into a [`Command::Snapshot`] or [`Command::Help`].
///
/// Configures the target [`CaptureScope`] (defaulting to [`CaptureScope::ActiveWindow`]),
/// tree traversal limits (`SnapshotOptions`), output encoding (`FormatOptions` or binary
/// frame mode via `--binary` / `--format binary` / `--format optk`), incremental delta
/// mode (`--delta`), optional file destination (`--out`), and optional daemon forwarding
/// (`--daemon` or `--socket <PATH>`, where `--socket` implicitly enables daemon mode).
/// Specifying `--json` disables binary mode and switches formatting to
/// [`OutputFormat::JsonPretty`].
///
/// # Inputs
/// - `args`: Slice of argument tokens following the `snapshot` subcommand.
///
/// # Returns
/// - `Ok(Command::Snapshot { scope, snap_opts, fmt_opts, binary, delta, out_path, use_daemon, socket })`
///   containing the validated capture, formatting, and routing configuration.
/// - `Ok(Command::Help)` if `-h` or `--help` is encountered.
///
/// # Errors
/// - Returns [`OptikosError::InvalidArgument`] if an unrecognized option is supplied, if a
///   flag expecting a value is missing its argument, or if a scope, format, or numeric limit
///   (`--max-depth`, `--max-nodes`, `--timeout-ms`, `--max-tokens`) fails to parse.
fn parse_snapshot(args: &[String]) -> OptikosResult<Command> {
    let mut scope = CaptureScope::ActiveWindow;
    let mut snap_opts = SnapshotOptions::default();
    let mut fmt_opts = FormatOptions::default();
    let mut binary = false;
    let mut delta = false;
    let mut out_path = None;
    let mut use_daemon = false;
    let mut socket = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => return Ok(Command::Help),
            "--daemon" => use_daemon = true,
            "--socket" => {
                i += 1;
                socket = Some(require_value(args, i, "--socket")?.to_owned());
                use_daemon = true;
            }
            "--scope" => {
                i += 1;
                let val = require_value(args, i, "--scope")?;
                scope = parse_scope(val)?;
            }
            "--format" => {
                i += 1;
                let val = require_value(args, i, "--format")?;
                if val.trim().eq_ignore_ascii_case("binary")
                    || val.trim().eq_ignore_ascii_case("optk")
                {
                    binary = true;
                } else {
                    binary = false;
                    fmt_opts.format = parse_format(val)?;
                }
            }
            "--binary" => binary = true,
            "--delta" => delta = true,
            "--json" => {
                binary = false;
                fmt_opts.format = OutputFormat::JsonPretty;
            }
            "--max-depth" => {
                i += 1;
                let val = require_value(args, i, "--max-depth")?;
                snap_opts.max_depth = parse_u32(val, "--max-depth")?;
            }
            "--max-nodes" => {
                i += 1;
                let val = require_value(args, i, "--max-nodes")?;
                snap_opts.max_nodes = parse_usize(val, "--max-nodes")?;
            }
            "--timeout-ms" => {
                i += 1;
                let val = require_value(args, i, "--timeout-ms")?;
                snap_opts.timeout_ms = parse_u64(val, "--timeout-ms")?;
            }
            "--max-tokens" => {
                i += 1;
                let val = require_value(args, i, "--max-tokens")?;
                fmt_opts.max_tokens = Some(parse_usize(val, "--max-tokens")?);
            }
            "--interactive-only" => snap_opts.interactive_only = true,
            "--include-offscreen" => snap_opts.include_offscreen = true,
            "--include-hidden" | "--include-hidden-windows" => {
                snap_opts.include_hidden_windows = true;
            }
            "--include-hashes" => fmt_opts.include_hashes = true,
            "--no-bounds" => fmt_opts.include_bounds = false,
            "--raw-meta" => snap_opts.include_raw_meta = true,
            "--out" => {
                i += 1;
                out_path = Some(require_value(args, i, "--out")?.to_owned());
            }
            other => {
                return Err(OptikosError::InvalidArgument(format!(
                    "unknown option '{other}' for `snapshot`"
                )));
            }
        }
        i += 1;
    }

    Ok(Command::Snapshot {
        scope,
        snap_opts,
        fmt_opts,
        binary,
        delta,
        out_path,
        use_daemon,
        socket,
    })
}

/// Parses flags and a positional selector expression for the `query` subcommand into a
/// [`Command::Query`] or [`Command::Help`].
///
/// Requires exactly one positional selector argument, which is parsed via
/// [`SelectorQuery::parse`]. Supports configuring the [`CaptureScope`] (defaulting to
/// [`CaptureScope::ActiveWindow`]), traversal options (`--include-offscreen`,
/// `--include-hidden`, `--raw-meta`, `--max-depth`, `--max-nodes`), JSON output (`--json`),
/// and optional daemon forwarding (`--daemon` or `--socket <PATH>`, where `--socket`
/// implicitly enables daemon mode).
///
/// # Inputs
/// - `args`: Slice of argument tokens following the `query` subcommand.
///
/// # Returns
/// - `Ok(Command::Query { scope, query, snap_opts, json, use_daemon, socket })` containing
///   the validated selector query, capture configuration, output format, and routing options.
/// - `Ok(Command::Help)` if `-h` or `--help` is encountered.
///
/// # Errors
/// - Returns [`OptikosError::InvalidArgument`] if no arguments are supplied, if the selector
///   expression is missing or duplicated, if an unrecognized `--` option is provided, if a
///   value-taking flag is missing its argument, if a numeric limit fails to parse, or if
///   [`SelectorQuery::parse`] rejects the selector syntax.
fn parse_query(args: &[String]) -> OptikosResult<Command> {
    if args.is_empty() {
        return Err(OptikosError::InvalidArgument(
            "`query` requires a selector expression (e.g., `optikos query \"role=Button\"`)".into(),
        ));
    }

    let mut scope = CaptureScope::ActiveWindow;
    let mut snap_opts = SnapshotOptions::default();
    let mut json = false;
    let mut raw_query: Option<String> = None;
    let mut use_daemon = false;
    let mut socket = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => return Ok(Command::Help),
            "--daemon" => use_daemon = true,
            "--socket" => {
                i += 1;
                socket = Some(require_value(args, i, "--socket")?.to_owned());
                use_daemon = true;
            }
            "--scope" => {
                i += 1;
                scope = parse_scope(require_value(args, i, "--scope")?)?;
            }
            "--json" => json = true,
            "--include-offscreen" => snap_opts.include_offscreen = true,
            "--include-hidden" => snap_opts.include_hidden_windows = true,
            "--raw-meta" => snap_opts.include_raw_meta = true,
            "--max-depth" => {
                i += 1;
                snap_opts.max_depth =
                    parse_u32(require_value(args, i, "--max-depth")?, "--max-depth")?;
            }
            "--max-nodes" => {
                i += 1;
                snap_opts.max_nodes =
                    parse_usize(require_value(args, i, "--max-nodes")?, "--max-nodes")?;
            }
            arg if arg.starts_with("--") => {
                return Err(OptikosError::InvalidArgument(format!(
                    "unknown option '{arg}' for `query`"
                )));
            }
            positional => {
                if raw_query.is_some() {
                    return Err(OptikosError::InvalidArgument(format!(
                        "unexpected extra positional argument '{positional}'"
                    )));
                }
                raw_query = Some(positional.to_owned());
            }
        }
        i += 1;
    }

    let query_str = raw_query.ok_or_else(|| {
        OptikosError::InvalidArgument("missing selector expression for `query`".into())
    })?;
    let query = SelectorQuery::parse(&query_str)?;

    Ok(Command::Query {
        scope,
        query,
        snap_opts,
        json,
        use_daemon,
        socket,
    })
}

/// Parses the action verb, flags, and positional arguments for the `act` subcommand into a
/// [`Command::Act`] or [`Command::Help`].
///
/// Expects a leading action verb (or `-h` / `--help` to short-circuit to [`Command::Help`]).
/// Separates `--`-prefixed flags from positional operands to populate [`ActionOptions`],
/// output mode (`--json`), daemon routing (`--daemon` or `--socket <PATH>`, where `--socket`
/// implicitly enables daemon mode), and verb-specific parameters (`--append`, `--mode`,
/// `--state`, `--target`, `--amount`, `--button`, `--count`).
///
/// Supports the following action verbs:
/// - Target actions: `click`, `double-click`, `right-click`, `toggle` (with optional
///   `--state`), `select`, `expand`, `collapse`, `scroll-into-view`, `realize-item`, and `focus`.
/// - Text and range actions: `set-text` (producing [`Action::AppendText`] when `--append` is
///   set, or [`Action::SetText`] with `clear_first: true` otherwise), `clear-text`, and
///   `set-range`.
/// - Input and coordinate actions: `scroll` (`up`, `down`, `left`, or `right` with optional
///   `--target` and `--amount`), `key` (single key or chord, producing [`Action::KeyPress`]
///   or [`Action::KeyCombo`] depending on modifiers), `click-at` (`<x> <y>` with optional
///   `--button` and `--count`), and `drag` (`<source> <destination>`).
/// - Window actions: `activate-window`, `minimize-window`, `maximize-window`,
///   `restore-window`, and `close-window`.
///
/// # Inputs
/// - `args`: Slice of argument tokens following the `act` subcommand.
///
/// # Returns
/// - `Ok(Command::Act { action, act_opts, json, use_daemon, socket })` containing the
///   validated action, execution options, output format, and routing configuration.
/// - `Ok(Command::Help)` if the first argument is `-h` or `--help`.
///
/// # Errors
/// - Returns [`OptikosError::InvalidArgument`] if no verb is supplied, if an unknown flag or
///   verb is encountered, if a flag expecting a value is missing its argument, if required
///   positional arguments are missing, or if any numeric value, toggle state, scroll amount,
///   scroll direction, mouse button, key chord, node target, or window identifier fails to parse.
fn parse_act(args: &[String]) -> OptikosResult<Command> {
    if args.is_empty() {
        return Err(OptikosError::InvalidArgument(
            "`act` requires a verb (`click`, `set-text`, `toggle`, `key`, etc.)".into(),
        ));
    }
    if matches!(args[0].as_str(), "-h" | "--help") {
        return Ok(Command::Help);
    }

    let verb = args[0].as_str();
    let rest = &args[1..];
    let mut act_opts = ActionOptions {
        max_scroll_pages: DEFAULT_MAX_SCROLL_PAGES,
        ..ActionOptions::default()
    };
    let mut json = false;
    let mut use_daemon = false;
    let mut socket = None;
    let mut positionals: Vec<String> = Vec::new();
    let mut append_mode = false;
    let mut entry_mode = TextEntryMode::Auto;
    let mut desired_toggle: Option<ToggleState> = None;
    let mut scroll_target: Option<NodeTarget> = None;
    let mut scroll_amount = ScrollAmount::Page;
    let mut key_target: Option<NodeTarget> = None;
    let mut mouse_button = MouseButton::Left;
    let mut click_count: u8 = 1;

    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--daemon" => use_daemon = true,
            "--socket" => {
                i += 1;
                socket = Some(require_value(rest, i, "--socket")?.to_owned());
                use_daemon = true;
            }
            "--json" => json = true,
            "--hardware" => act_opts.force_hardware = true,
            "--semantic-only" => act_opts.semantic_only = true,
            "--allow-first" => act_opts.allow_first_match = true,
            "--restore-cursor" => act_opts.restore_cursor = true,
            "--no-scroll" => act_opts.auto_scroll_into_view = false,
            "--scroll-to-find" => act_opts.scroll_to_find = true,
            "--max-scroll-pages" => {
                i += 1;
                act_opts.max_scroll_pages = parse_u32(
                    require_value(rest, i, "--max-scroll-pages")?,
                    "--max-scroll-pages",
                )?;
            }
            "--append" => append_mode = true,
            "--expected-snapshot" => {
                i += 1;
                act_opts.expected_snapshot_id = Some(parse_u64(
                    require_value(rest, i, "--expected-snapshot")?,
                    "--expected-snapshot",
                )?);
            }
            "--key-delay-ms" => {
                i += 1;
                act_opts.key_delay_ms =
                    parse_u64(require_value(rest, i, "--key-delay-ms")?, "--key-delay-ms")?;
            }
            "--settle" => {
                i += 1;
                act_opts.settle = parse_settle(require_value(rest, i, "--settle")?)?;
            }
            "--mode" => {
                i += 1;
                entry_mode = parse_entry_mode(require_value(rest, i, "--mode")?)?;
            }
            "--state" => {
                i += 1;
                let s = require_value(rest, i, "--state")?;
                desired_toggle = Some(match s.to_ascii_lowercase().as_str() {
                    "on" | "true" | "1" | "checked" => ToggleState::On,
                    "off" | "false" | "0" | "unchecked" => ToggleState::Off,
                    "indeterminate" | "mixed" => ToggleState::Indeterminate,
                    _ => {
                        return Err(OptikosError::InvalidArgument(format!(
                            "invalid --state '{s}' (expected on|off|indeterminate)"
                        )));
                    }
                });
            }
            "--target" => {
                i += 1;
                let t = NodeTarget::parse(require_value(rest, i, "--target")?)?;
                scroll_target = Some(t.clone());
                key_target = Some(t);
            }
            "--amount" => {
                i += 1;
                let a = require_value(rest, i, "--amount")?;
                scroll_amount = if a.eq_ignore_ascii_case("page") {
                    ScrollAmount::Page
                } else if a.eq_ignore_ascii_case("line") {
                    ScrollAmount::Line
                } else if let Some(px) = a.strip_prefix("px:") {
                    let v = px.parse::<i32>().map_err(|_| {
                        OptikosError::InvalidArgument(format!("invalid pixel scroll '{a}'"))
                    })?;
                    ScrollAmount::Pixels(v)
                } else {
                    return Err(OptikosError::InvalidArgument(format!(
                        "invalid --amount '{a}' (expected page|line|px:<N>)"
                    )));
                };
            }
            "--button" => {
                i += 1;
                let b = require_value(rest, i, "--button")?;
                mouse_button = match b.to_ascii_lowercase().as_str() {
                    "left" => MouseButton::Left,
                    "right" => MouseButton::Right,
                    "middle" => MouseButton::Middle,
                    _ => {
                        return Err(OptikosError::InvalidArgument(format!(
                            "invalid --button '{b}' (expected left|right|middle)"
                        )));
                    }
                };
            }
            "--count" => {
                i += 1;
                let c = require_value(rest, i, "--count")?;
                click_count = c.parse::<u8>().map_err(|_| {
                    OptikosError::InvalidArgument(format!("invalid --count '{c}'"))
                })?;
            }
            arg if arg.starts_with("--") => {
                return Err(OptikosError::InvalidArgument(format!(
                    "unknown option '{arg}' for `act {verb}`"
                )));
            }
            pos => positionals.push(pos.to_owned()),
        }
        i += 1;
    }

    let action = match verb {
        "click" => Action::Click {
            target: parse_req_target(&positionals, 0, "click")?,
        },
        "double-click" => Action::DoubleClick {
            target: parse_req_target(&positionals, 0, "double-click")?,
        },
        "right-click" => Action::RightClick {
            target: parse_req_target(&positionals, 0, "right-click")?,
        },
        "toggle" => Action::Toggle {
            target: parse_req_target(&positionals, 0, "toggle")?,
            desired_state: desired_toggle,
        },
        "select" => Action::Select {
            target: parse_req_target(&positionals, 0, "select")?,
        },
        "expand" => Action::Expand {
            target: parse_req_target(&positionals, 0, "expand")?,
        },
        "collapse" => Action::Collapse {
            target: parse_req_target(&positionals, 0, "collapse")?,
        },
        "scroll-into-view" => Action::ScrollIntoView {
            target: parse_req_target(&positionals, 0, "scroll-into-view")?,
        },
        "realize-item" => Action::RealizeItem {
            target: parse_req_target(&positionals, 0, "realize-item")?,
        },
        "focus" => Action::Focus {
            target: parse_req_target(&positionals, 0, "focus")?,
        },
        "set-text" => {
            let target = parse_req_target(&positionals, 0, "set-text")?;
            let text = positionals.get(1).cloned().ok_or_else(|| {
                OptikosError::InvalidArgument("`act set-text` requires <target> <text>".into())
            })?;
            if append_mode {
                Action::AppendText {
                    target,
                    text,
                    entry_mode,
                }
            } else {
                Action::SetText {
                    target,
                    text,
                    clear_first: true,
                    entry_mode,
                }
            }
        }
        "clear-text" => Action::ClearText {
            target: parse_req_target(&positionals, 0, "clear-text")?,
        },
        "set-range" => {
            let target = parse_req_target(&positionals, 0, "set-range")?;
            let val_str = positionals.get(1).ok_or_else(|| {
                OptikosError::InvalidArgument("`act set-range` requires <target> <value>".into())
            })?;
            let value = val_str.parse::<f64>().map_err(|_| {
                OptikosError::InvalidArgument(format!("invalid numeric range value '{val_str}'"))
            })?;
            Action::SetRangeValue { target, value }
        }
        "scroll" => {
            let dir_str = positionals.first().ok_or_else(|| {
                OptikosError::InvalidArgument(
                    "`act scroll` requires direction (up|down|left|right)".into(),
                )
            })?;
            let direction = match dir_str.to_ascii_lowercase().as_str() {
                "up" => ScrollDirection::Up,
                "down" => ScrollDirection::Down,
                "left" => ScrollDirection::Left,
                "right" => ScrollDirection::Right,
                _ => {
                    return Err(OptikosError::InvalidArgument(format!(
                        "invalid scroll direction '{dir_str}'"
                    )));
                }
            };
            Action::Scroll {
                target: scroll_target,
                direction,
                amount: scroll_amount,
            }
        }
        "key" => {
            let chord_str = positionals.first().ok_or_else(|| {
                OptikosError::InvalidArgument(
                    "`act key` requires a key or chord (e.g., Enter, Ctrl+S)".into(),
                )
            })?;
            let (mods, key) = parse_key_chord(chord_str)?;
            if mods.is_empty() {
                Action::KeyPress {
                    target: key_target,
                    key,
                }
            } else {
                Action::KeyCombo {
                    target: key_target,
                    modifiers: mods,
                    key,
                }
            }
        }
        "click-at" => {
            let x_str = positionals.first().ok_or_else(|| {
                OptikosError::InvalidArgument("`act click-at` requires <x> <y>".into())
            })?;
            let y_str = positionals.get(1).ok_or_else(|| {
                OptikosError::InvalidArgument("`act click-at` requires <x> <y>".into())
            })?;
            let x = x_str.parse::<i32>().map_err(|_| {
                OptikosError::InvalidArgument(format!("invalid x coordinate '{x_str}'"))
            })?;
            let y = y_str.parse::<i32>().map_err(|_| {
                OptikosError::InvalidArgument(format!("invalid y coordinate '{y_str}'"))
            })?;
            Action::MouseClickAt {
                point: Point::new(x, y),
                button: mouse_button,
                click_count,
            }
        }
        "drag" => {
            let source = parse_req_target(&positionals, 0, "drag")?;
            let destination = parse_req_target(&positionals, 1, "drag")?;
            Action::DragAndDrop {
                source,
                destination,
            }
        }
        "activate-window" => Action::ActivateWindow {
            window_id: parse_window_id_arg(positionals.first(), "activate-window")?,
        },
        "minimize-window" => Action::MinimizeWindow {
            window_id: parse_window_id_arg(positionals.first(), "minimize-window")?,
        },
        "maximize-window" => Action::MaximizeWindow {
            window_id: parse_window_id_arg(positionals.first(), "maximize-window")?,
        },
        "restore-window" => Action::RestoreWindow {
            window_id: parse_window_id_arg(positionals.first(), "restore-window")?,
        },
        "close-window" => Action::CloseWindow {
            window_id: parse_window_id_arg(positionals.first(), "close-window")?,
        },
        other => {
            return Err(OptikosError::InvalidArgument(format!(
                "unknown action verb '{other}'"
            )));
        }
    };

    Ok(Command::Act {
        action,
        act_opts,
        json,
        use_daemon,
        socket,
    })
}

/// Parses flags for the `watch` subcommand into a [`Command::Watch`] or [`Command::Help`].
///
/// Configures the [`EventFilter`] (optional process ID via `--pid`, window handle via
/// `--window`, and comma-separated event categories via `--events`), an optional event
/// limit (`--max-events`), and optional daemon forwarding (`--daemon` or `--socket <PATH>`,
/// where `--socket` implicitly enables daemon mode). Passing `--events` resets all
/// category flags before enabling only the listed categories (`focus`, `window`,
/// `structure`, `property`, `alert`/`live`/`live-region`, or `all`).
///
/// # Inputs
/// - `args`: Slice of argument tokens following the `watch` subcommand.
///
/// # Returns
/// - `Ok(Command::Watch { filter, max_events, use_daemon, socket })` containing the
///   validated event filter, optional event count cap, and routing configuration.
/// - `Ok(Command::Help)` if `-h` or `--help` is encountered.
///
/// # Errors
/// - Returns [`OptikosError::InvalidArgument`] if an unrecognized option or event category
///   is supplied, if a value-taking flag is missing its argument, or if `--pid`, `--window`,
///   or `--max-events` fails to parse.
fn parse_watch(args: &[String]) -> OptikosResult<Command> {
    let mut filter = EventFilter::default();
    let mut max_events: Option<usize> = None;
    let mut use_daemon = false;
    let mut socket = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => return Ok(Command::Help),
            "--daemon" => use_daemon = true,
            "--socket" => {
                i += 1;
                socket = Some(require_value(args, i, "--socket")?.to_owned());
                use_daemon = true;
            }
            "--pid" => {
                i += 1;
                filter.pid = Some(parse_u32(require_value(args, i, "--pid")?, "--pid")?);
            }
            "--window" => {
                i += 1;
                filter.window_id = Some(parse_hex_or_dec_u64(require_value(args, i, "--window")?)?);
            }
            "--max-events" => {
                i += 1;
                max_events = Some(parse_usize(
                    require_value(args, i, "--max-events")?,
                    "--max-events",
                )?);
            }
            "--events" => {
                i += 1;
                let list = require_value(args, i, "--events")?;
                filter.include_focus = false;
                filter.include_window = false;
                filter.include_structure = false;
                filter.include_property = false;
                filter.include_live_region = false;
                for item in list.split(',') {
                    match item.trim().to_ascii_lowercase().as_str() {
                        "focus" => filter.include_focus = true,
                        "window" => filter.include_window = true,
                        "structure" => filter.include_structure = true,
                        "property" => filter.include_property = true,
                        "alert" | "live" | "live-region" => filter.include_live_region = true,
                        "all" => {
                            filter.include_focus = true;
                            filter.include_window = true;
                            filter.include_structure = true;
                            filter.include_property = true;
                            filter.include_live_region = true;
                        }
                        unknown => {
                            return Err(OptikosError::InvalidArgument(format!(
                                "unknown event category '{unknown}'"
                            )));
                        }
                    }
                }
            }
            other => {
                return Err(OptikosError::InvalidArgument(format!(
                    "unknown option '{other}' for `watch`"
                )));
            }
        }
        i += 1;
    }

    Ok(Command::Watch {
        filter,
        max_events,
        use_daemon,
        socket,
    })
}

/// Retrieves the required argument value following a value-taking CLI flag.
///
/// # Inputs
/// - `args`: Full slice of argument tokens being parsed.
/// - `idx`: Index at which the flag's value is expected to reside.
/// - `flag`: Name of the flag (used for diagnostic error messages).
///
/// # Returns
/// - `Ok(&str)` borrowing the argument string at `idx`.
///
/// # Errors
/// - Returns [`OptikosError::InvalidArgument`] if `idx` is out of bounds (the flag was
///   supplied without a following value).
fn require_value<'a>(args: &'a [String], idx: usize, flag: &str) -> OptikosResult<&'a str> {
    args.get(idx)
        .map(String::as_str)
        .ok_or_else(|| OptikosError::InvalidArgument(format!("flag '{flag}' requires a value")))
}

/// Parses a `--scope` argument string into a [`CaptureScope`].
///
/// Trims surrounding whitespace and recognizes the following formats:
/// - `"active"` or `"active-window"` (case-insensitive): [`CaptureScope::ActiveWindow`].
/// - `"desktop"` (case-insensitive): [`CaptureScope::Desktop`].
/// - `"pid:<N>"`: [`CaptureScope::ProcessId`].
/// - `"hwnd:<ID>"` or `"window:<ID>"`: [`CaptureScope::WindowHandle`] (hex or decimal).
/// - `"ref:<N>"` or `"@<N>"`: [`CaptureScope::SubtreeRoot`] keyed by `ref_id`.
/// - `"hash:<HEX>"` or `"#<HEX>"` (optional `0x`/`0X` prefix): [`CaptureScope::SubtreeRoot`]
///   keyed by `stable_hash`.
/// - `"title:<TEXT>"` or `"app:<TEXT>"`: [`CaptureScope::AppNameOrTitle`].
/// - Any unrecognized string falls back to [`CaptureScope::AppNameOrTitle`] using the
///   trimmed input verbatim.
///
/// # Inputs
/// - `raw`: Raw `--scope` value string from the command line.
///
/// # Returns
/// - `Ok(CaptureScope)` corresponding to the parsed target scope.
///
/// # Errors
/// - Returns [`OptikosError::InvalidArgument`] if a typed prefix (`pid:`, `hwnd:`,
///   `window:`, `ref:`, `@`, `hash:`, or `#`) is followed by an invalid integer or hex value.
fn parse_scope(raw: &str) -> OptikosResult<CaptureScope> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("active") || trimmed.eq_ignore_ascii_case("active-window") {
        return Ok(CaptureScope::ActiveWindow);
    }
    if trimmed.eq_ignore_ascii_case("desktop") {
        return Ok(CaptureScope::Desktop);
    }
    if let Some(pid_str) = trimmed.strip_prefix("pid:") {
        let pid = parse_u32(pid_str, "--scope pid:<N>")?;
        return Ok(CaptureScope::ProcessId(pid));
    }
    if let Some(hwnd_str) = trimmed
        .strip_prefix("hwnd:")
        .or_else(|| trimmed.strip_prefix("window:"))
    {
        let id = parse_hex_or_dec_u64(hwnd_str)?;
        return Ok(CaptureScope::WindowHandle(id));
    }
    if let Some(ref_str) = trimmed
        .strip_prefix("ref:")
        .or_else(|| trimmed.strip_prefix('@'))
    {
        let ref_id = parse_u32(ref_str, "--scope ref:<N>")?;
        return Ok(CaptureScope::SubtreeRoot {
            ref_id: Some(ref_id),
            stable_hash: None,
        });
    }
    if let Some(hash_str) = trimmed
        .strip_prefix("hash:")
        .or_else(|| trimmed.strip_prefix('#'))
    {
        let stripped = hash_str
            .strip_prefix("0x")
            .or_else(|| hash_str.strip_prefix("0X"))
            .unwrap_or(hash_str);
        let stable_hash = u64::from_str_radix(stripped, 16).map_err(|_| {
            OptikosError::InvalidArgument(format!(
                "invalid hex stable_hash for --scope: '{trimmed}'"
            ))
        })?;
        return Ok(CaptureScope::SubtreeRoot {
            ref_id: None,
            stable_hash: Some(stable_hash),
        });
    }
    if let Some(title) = trimmed
        .strip_prefix("title:")
        .or_else(|| trimmed.strip_prefix("app:"))
    {
        return Ok(CaptureScope::AppNameOrTitle(title.to_owned()));
    }
    Ok(CaptureScope::AppNameOrTitle(trimmed.to_owned()))
}

/// Parses a `--format` argument string into an [`OutputFormat`].
///
/// Trims whitespace and matches case-insensitively:
/// - `"dsl"`, `"compact"`, or `"compact-dsl"`: [`OutputFormat::CompactDsl`].
/// - `"json"`: [`OutputFormat::Json`].
/// - `"json-pretty"` or `"pretty"`: [`OutputFormat::JsonPretty`].
///
/// # Inputs
/// - `raw`: Raw `--format` value string from the command line.
///
/// # Returns
/// - `Ok(OutputFormat)` corresponding to the requested text output format.
///
/// # Errors
/// - Returns [`OptikosError::InvalidArgument`] if the format string is unrecognized.
fn parse_format(raw: &str) -> OptikosResult<OutputFormat> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "dsl" | "compact" | "compact-dsl" => Ok(OutputFormat::CompactDsl),
        "json" => Ok(OutputFormat::Json),
        "json-pretty" | "pretty" => Ok(OutputFormat::JsonPretty),
        other => Err(OptikosError::InvalidArgument(format!(
            "unsupported format '{other}' (expected dsl|json|json-pretty|binary)"
        ))),
    }
}

/// Parses a `--mode` argument string into a [`TextEntryMode`].
///
/// Trims whitespace and matches case-insensitively:
/// - `"auto"`: [`TextEntryMode::Auto`].
/// - `"semantic"` or `"value"`: [`TextEntryMode::SemanticValue`].
/// - `"keys"`, `"keystrokes"`, or `"unicode"`: [`TextEntryMode::UnicodeKeystrokes`].
/// - `"paste"` or `"clipboard"`: [`TextEntryMode::ClipboardPaste`].
///
/// # Inputs
/// - `raw`: Raw `--mode` value string from the command line.
///
/// # Returns
/// - `Ok(TextEntryMode)` specifying how text should be injected into a target control.
///
/// # Errors
/// - Returns [`OptikosError::InvalidArgument`] if the mode string is unrecognized.
fn parse_entry_mode(raw: &str) -> OptikosResult<TextEntryMode> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "auto" => Ok(TextEntryMode::Auto),
        "semantic" | "value" => Ok(TextEntryMode::SemanticValue),
        "keys" | "keystrokes" | "unicode" => Ok(TextEntryMode::UnicodeKeystrokes),
        "paste" | "clipboard" => Ok(TextEntryMode::ClipboardPaste),
        other => Err(OptikosError::InvalidArgument(format!(
            "invalid --mode '{other}' (expected auto|semantic|keys|paste)"
        ))),
    }
}

/// Parses a `--settle` argument string into a [`SettlePolicy`].
///
/// Trims whitespace and recognizes:
/// - `"none"` (case-insensitive): [`SettlePolicy::None`].
/// - `"quiet"` (case-insensitive): [`SettlePolicy::default()`].
/// - `"delay:<ms>"`: [`SettlePolicy::FixedDelay`] with the parsed millisecond duration.
/// - `"verify:<selector>"`: [`SettlePolicy::VerifyCondition`] using the parsed
///   [`SelectorQuery`] and a default `2000` ms timeout.
///
/// # Inputs
/// - `raw`: Raw `--settle` value string from the command line.
///
/// # Returns
/// - `Ok(SettlePolicy)` representing the post-action stabilization strategy.
///
/// # Errors
/// - Returns [`OptikosError::InvalidArgument`] if the policy format is unrecognized, if
///   `delay:<ms>` contains an invalid `u64`, or if [`SelectorQuery::parse`] rejects the
///   `verify:<selector>` expression.
fn parse_settle(raw: &str) -> OptikosResult<SettlePolicy> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("none") {
        return Ok(SettlePolicy::None);
    }
    if trimmed.eq_ignore_ascii_case("quiet") {
        return Ok(SettlePolicy::default());
    }
    if let Some(ms_str) = trimmed.strip_prefix("delay:") {
        let ms = parse_u64(ms_str, "--settle delay:<ms>")?;
        return Ok(SettlePolicy::FixedDelay(ms));
    }
    if let Some(cond_str) = trimmed.strip_prefix("verify:") {
        let query = SelectorQuery::parse(cond_str)?;
        return Ok(SettlePolicy::VerifyCondition {
            condition: query,
            timeout_ms: 2_000,
        });
    }
    Err(OptikosError::InvalidArgument(format!(
        "invalid --settle '{trimmed}' (expected none|quiet|delay:<ms>|verify:<selector>)"
    )))
}

/// Extracts and parses a required positional [`NodeTarget`] argument for an `act` verb.
///
/// # Inputs
/// - `positionals`: Collected positional arguments for the current `act` invocation.
/// - `idx`: Zero-based index where the target argument is expected.
/// - `verb`: Name of the `act` verb (used in error diagnostics).
///
/// # Returns
/// - `Ok(NodeTarget)` parsed via [`NodeTarget::parse`].
///
/// # Errors
/// - Returns [`OptikosError::InvalidArgument`] if `positionals` has no element at `idx`
///   or if [`NodeTarget::parse`] rejects the target syntax.
fn parse_req_target(positionals: &[String], idx: usize, verb: &str) -> OptikosResult<NodeTarget> {
    let raw = positionals.get(idx).ok_or_else(|| {
        OptikosError::InvalidArgument(format!("`act {verb}` requires target argument #{}", idx + 1))
    })?;
    NodeTarget::parse(raw)
}

/// Extracts and parses a required window identifier argument (`<window_id>`) as a `u64`.
///
/// Accepts either hexadecimal (prefixed with `0x`/`0X`) or decimal strings via
/// [`parse_hex_or_dec_u64`].
///
/// # Inputs
/// - `raw`: Optional reference to the raw window identifier positional string.
/// - `verb`: Name of the window `act` verb (used in error diagnostics).
///
/// # Returns
/// - `Ok(u64)` representing the native window handle/identifier.
///
/// # Errors
/// - Returns [`OptikosError::InvalidArgument`] if `raw` is `None` or if the string cannot
///   be parsed as a hexadecimal or decimal `u64`.
fn parse_window_id_arg(raw: Option<&String>, verb: &str) -> OptikosResult<u64> {
    let s = raw.ok_or_else(|| {
        OptikosError::InvalidArgument(format!("`act {verb}` requires <window_id>"))
    })?;
    parse_hex_or_dec_u64(s)
}

/// Parses a `u64` from either a hexadecimal string (with `0x` or `0X` prefix) or a decimal string.
///
/// # Inputs
/// - `raw`: Raw numeric string (surrounding whitespace is trimmed).
///
/// # Returns
/// - `Ok(u64)` containing the parsed unsigned 64-bit integer.
///
/// # Errors
/// - Returns [`OptikosError::InvalidArgument`] if the string fails to parse in the
///   detected base.
fn parse_hex_or_dec_u64(raw: &str) -> OptikosResult<u64> {
    let trimmed = raw.trim();
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        u64::from_str_radix(hex, 16)
            .map_err(|_| OptikosError::InvalidArgument(format!("invalid hex integer '{trimmed}'")))
    } else {
        trimmed
            .parse::<u64>()
            .map_err(|_| OptikosError::InvalidArgument(format!("invalid integer '{trimmed}'")))
    }
}

/// Parses a trimmed string into a `u32` with contextual error labeling.
///
/// # Inputs
/// - `raw`: Raw integer string to parse.
/// - `label`: Flag or option name included in the error message on failure.
///
/// # Returns
/// - `Ok(u32)` containing the parsed unsigned 32-bit integer.
///
/// # Errors
/// - Returns [`OptikosError::InvalidArgument`] if `raw` is not a valid `u32`.
fn parse_u32(raw: &str, label: &str) -> OptikosResult<u32> {
    raw.trim()
        .parse::<u32>()
        .map_err(|_| OptikosError::InvalidArgument(format!("invalid integer for {label}: '{raw}'")))
}

/// Parses a trimmed string into a `u64` with contextual error labeling.
///
/// # Inputs
/// - `raw`: Raw integer string to parse.
/// - `label`: Flag or option name included in the error message on failure.
///
/// # Returns
/// - `Ok(u64)` containing the parsed unsigned 64-bit integer.
///
/// # Errors
/// - Returns [`OptikosError::InvalidArgument`] if `raw` is not a valid `u64`.
fn parse_u64(raw: &str, label: &str) -> OptikosResult<u64> {
    raw.trim()
        .parse::<u64>()
        .map_err(|_| OptikosError::InvalidArgument(format!("invalid integer for {label}: '{raw}'")))
}

/// Parses a trimmed string into a `usize` with contextual error labeling.
///
/// # Inputs
/// - `raw`: Raw integer string to parse.
/// - `label`: Flag or option name included in the error message on failure.
///
/// # Returns
/// - `Ok(usize)` containing the parsed pointer-sized unsigned integer.
///
/// # Errors
/// - Returns [`OptikosError::InvalidArgument`] if `raw` is not a valid `usize`.
fn parse_usize(raw: &str, label: &str) -> OptikosResult<usize> {
    raw.trim()
        .parse::<usize>()
        .map_err(|_| OptikosError::InvalidArgument(format!("invalid integer for {label}: '{raw}'")))
}

/// Parses a `+`-delimited key or modifier chord string (e.g., `"Enter"`, `"Ctrl+S"`) into a
/// `(ModifierMask, KeyCode)` tuple.
///
/// Splits on `+`, trims whitespace, and discards empty segments. All leading segments are
/// interpreted as modifiers (`ctrl`/`control`, `alt`/`option`, `shift`,
/// `meta`/`win`/`cmd`/`super`), while the final segment is mapped to a [`KeyCode`]:
/// - Common named keys (`enter`/`return`, `tab`, `esc`/`escape`, `backspace`/`bs`,
///   `del`/`delete`, `space`, arrows, `home`, `end`, `pageup`/`pgup`, `pagedown`/`pgdn`).
/// - Function keys `F1`–`F24`.
/// - Single Unicode characters as [`KeyCode::Char`].
/// - Any remaining multi-character tokens as [`KeyCode::Named`].
///
/// # Inputs
/// - `raw`: Raw key or chord specification string from `optikos act key`.
///
/// # Returns
/// - `Ok((ModifierMask, KeyCode))` containing the combined modifier bitmask and primary key.
///
/// # Errors
/// - Returns [`OptikosError::InvalidArgument`] if `raw` yields no non-empty segments or
///   contains an unrecognized modifier name.
fn parse_key_chord(raw: &str) -> OptikosResult<(ModifierMask, KeyCode)> {
    let parts: Vec<&str> = raw
        .split('+')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        return Err(OptikosError::InvalidArgument("empty key chord".into()));
    }

    let mut mods = ModifierMask::empty();
    for &part in &parts[..parts.len() - 1] {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => mods.insert(ModifierMask::CTRL),
            "alt" | "option" => mods.insert(ModifierMask::ALT),
            "shift" => mods.insert(ModifierMask::SHIFT),
            "meta" | "win" | "cmd" | "super" => mods.insert(ModifierMask::META),
            other => {
                return Err(OptikosError::InvalidArgument(format!(
                    "unknown key modifier '{other}'"
                )));
            }
        }
    }

    let key_part = parts[parts.len() - 1];
    let key = match key_part.to_ascii_lowercase().as_str() {
        "enter" | "return" => KeyCode::Enter,
        "tab" => KeyCode::Tab,
        "esc" | "escape" => KeyCode::Escape,
        "backspace" | "bs" => KeyCode::Backspace,
        "del" | "delete" => KeyCode::Delete,
        "space" => KeyCode::Space,
        "up" | "arrowup" => KeyCode::ArrowUp,
        "down" | "arrowdown" => KeyCode::ArrowDown,
        "left" | "arrowleft" => KeyCode::ArrowLeft,
        "right" | "arrowright" => KeyCode::ArrowRight,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "pageup" | "pgup" => KeyCode::PageUp,
        "pagedown" | "pgdn" => KeyCode::PageDown,
        s if s.starts_with('f') && s.len() <= 3 => {
            if let Ok(num) = s[1..].parse::<u8>() {
                if (1..=24).contains(&num) {
                    KeyCode::F(num)
                } else {
                    KeyCode::Named(key_part.to_owned())
                }
            } else if key_part.chars().count() == 1 {
                KeyCode::Char(key_part.chars().next().unwrap())
            } else {
                KeyCode::Named(key_part.to_owned())
            }
        }
        _ if key_part.chars().count() == 1 => KeyCode::Char(key_part.chars().next().unwrap()),
        _ => KeyCode::Named(key_part.to_owned()),
    };

    Ok((mods, key))
}