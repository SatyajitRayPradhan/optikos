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

/// Default bind address for `optikos mcp --sse`.
pub const DEFAULT_MCP_SSE_BIND: &str = "127.0.0.1:3777";

/// Default idle shutdown timeout for `optikos daemon` in seconds (0 = never exit).
pub const DEFAULT_DAEMON_IDLE_TIMEOUT_SEC: u64 = 0;

/// Parsed top-level CLI subcommand (SPEC §9.3.A).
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

fn require_value<'a>(args: &'a [String], idx: usize, flag: &str) -> OptikosResult<&'a str> {
    args.get(idx)
        .map(String::as_str)
        .ok_or_else(|| OptikosError::InvalidArgument(format!("flag '{flag}' requires a value")))
}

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

fn parse_req_target(positionals: &[String], idx: usize, verb: &str) -> OptikosResult<NodeTarget> {
    let raw = positionals.get(idx).ok_or_else(|| {
        OptikosError::InvalidArgument(format!("`act {verb}` requires target argument #{}", idx + 1))
    })?;
    NodeTarget::parse(raw)
}

fn parse_window_id_arg(raw: Option<&String>, verb: &str) -> OptikosResult<u64> {
    let s = raw.ok_or_else(|| {
        OptikosError::InvalidArgument(format!("`act {verb}` requires <window_id>"))
    })?;
    parse_hex_or_dec_u64(s)
}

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

fn parse_u32(raw: &str, label: &str) -> OptikosResult<u32> {
    raw.trim()
        .parse::<u32>()
        .map_err(|_| OptikosError::InvalidArgument(format!("invalid integer for {label}: '{raw}'")))
}

fn parse_u64(raw: &str, label: &str) -> OptikosResult<u64> {
    raw.trim()
        .parse::<u64>()
        .map_err(|_| OptikosError::InvalidArgument(format!("invalid integer for {label}: '{raw}'")))
}

fn parse_usize(raw: &str, label: &str) -> OptikosResult<usize> {
    raw.trim()
        .parse::<usize>()
        .map_err(|_| OptikosError::InvalidArgument(format!("invalid integer for {label}: '{raw}'")))
}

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