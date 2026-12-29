//! Entry point and command dispatcher for the `optikos` CLI executable.
//!
//! Coordinates argument parsing, platform driver instantiation, daemon IPC forwarding,
//! direct local execution (`doctor`, `snapshot`, `query`, `act`, `watch`), and the
//! Model Context Protocol (MCP) JSON-RPC 2.0 server over `stdio` and SSE.

/// Command-line argument parsing, command definitions, and help text formatting.
pub mod args;
/// Background daemon lifecycle management, IPC framing, and client/server commands.
pub mod daemon;
/// Platform-specific driver selection and instantiation based on the host OS.
pub mod dispatch;
/// Server-Sent Events (SSE) transport layer for the Model Context Protocol (MCP) server.
pub mod mcp_sse;

use std::env;
use std::fs;
use std::io::{self, BufRead, Write};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use optikos_core::action::{Action, ActionOptions};
use optikos_core::codec::{encode_binary_frame, encode_snapshot, FormatOptions, OutputFormat};
use optikos_core::driver::PlatformDriver;
use optikos_core::error::{OptikosError, OptikosResult};
use optikos_core::event::EventFilter;
use optikos_core::query::{NodeTarget, SelectorQuery};
use optikos_core::snapshot::{CaptureScope, SnapshotOptions};
use serde_json::{json, Value};

use crate::args::{parse_cli_args, Command, HELP_TEXT};
use crate::daemon::DaemonCommand;
use crate::dispatch::create_platform_driver;

/// Entry point for the `optikos` CLI executable.
///
/// Delegates execution to [`run`] and translates the resulting [`OptikosResult`]
/// into a process [`ExitCode`]. On failure, prints a formatted diagnostic message
/// containing the numeric status code to `stderr` before exiting.
///
/// # Inputs
/// - None directly; reads process arguments and environment via [`run`].
///
/// # Returns
/// - [`ExitCode::SUCCESS`] (`0`) when execution completes without error.
/// - The numeric status code from [`OptikosError::status_code`] converted to `u8`,
///   falling back to `10` if the code does not fit in a `u8`.
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error[{}]: {err}", err.status_code());
            let code = u8::try_from(err.status_code()).unwrap_or(10);
            ExitCode::from(code)
        }
    }
}

/// Constructs and initializes a multithreaded Tokio async runtime with all I/O
/// and timer drivers enabled.
///
/// Used by CLI commands that require asynchronous networking, stdio streaming,
/// signal handling, or timer support (such as the daemon and MCP transports).
///
/// # Inputs
/// - None.
///
/// # Returns
/// - `Ok(tokio::runtime::Runtime)` ready to execute async tasks via `block_on`.
///
/// # Errors
/// - Returns [`OptikosError::Driver`] if the operating system fails to spawn the
///   runtime threads or initialize the underlying I/O reactor.
fn build_runtime() -> OptikosResult<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| OptikosError::Driver(format!("failed to initialize tokio runtime: {e}")))
}

/// Parses command-line arguments and dispatches execution for all `optikos` CLI subcommands.
///
/// Handles the full command lifecycle across local driver execution and daemon-forwarded
/// requests, including `help`, `version`, `doctor`, `daemon`, `snapshot`, `query`, `act`,
/// `watch`, and `mcp` (both stdio and SSE transports).
///
/// # Inputs
/// - None directly; reads process arguments from [`std::env::args`] and delegates parsing
///   to [`parse_cli_args`].
///
/// # Returns
/// - `Ok(())` when the selected subcommand completes successfully.
///
/// # Errors
/// - Returns [`OptikosError::InvalidArgument`] if CLI arguments are invalid or if `--delta`
///   is used on `snapshot` without `--daemon`.
/// - Returns [`OptikosError::Codec`] if JSON serialization or binary frame encoding fails.
/// - Returns [`OptikosError::Driver`] if driver initialization, runtime creation, daemon RPC,
///   platform operations, or event stream output fails.
fn run() -> OptikosResult<()> {
    let cmd = parse_cli_args(env::args())?;

    match cmd {
        Command::Help => {
            print!("{HELP_TEXT}");
            Ok(())
        }
        Command::Version => {
            println!(
                "optikos {} (core {})",
                env!("CARGO_PKG_VERSION"),
                optikos_core::CORE_VERSION
            );
            Ok(())
        }
        Command::Doctor { json } => {
            let driver = create_platform_driver()?;
            let report = driver.check_permissions()?;
            if json {
                let out = serde_json::to_string_pretty(&report)
                    .map_err(|e| OptikosError::Codec(e.to_string()))?;
                println!("{out}");
            } else {
                println!("Platform:        {}", report.platform);
                println!(
                    "Accessibility:   {}",
                    if report.accessibility_granted {
                        "GRANTED"
                    } else {
                        "DENIED"
                    }
                );
                println!(
                    "Input Injection: {}",
                    if report.input_injection_available {
                        "AVAILABLE"
                    } else {
                        "UNAVAILABLE"
                    }
                );
                println!("Displays:        {}", report.displays.len());
                for d in &report.displays {
                    println!(
                        "  - {} {}x{} @ ({},{}) scale={:.2}x{}",
                        d.id,
                        d.bounds.width,
                        d.bounds.height,
                        d.bounds.x,
                        d.bounds.y,
                        d.scale_factor,
                        if d.is_primary { " [primary]" } else { "" }
                    );
                }
                for diag in &report.diagnostics {
                    println!("Diagnostic:      {diag}");
                }
            }
            Ok(())
        }
        Command::Daemon {
            socket,
            idle_timeout_sec,
        } => {
            let driver = create_platform_driver()?;
            let rt = build_runtime()?;
            rt.block_on(daemon::run_server(driver, socket, idle_timeout_sec))
        }
        Command::Snapshot {
            scope,
            snap_opts,
            fmt_opts,
            binary,
            delta,
            out_path,
            use_daemon,
            socket,
        } => {
            if use_daemon {
                let rt = build_runtime()?;
                let resp = rt.block_on(daemon::send_request(
                    socket.as_deref(),
                    DaemonCommand::Snapshot {
                        scope,
                        snap_opts,
                        fmt_opts,
                        binary,
                        delta,
                    },
                ))?;
                if !resp.ok {
                    return Err(OptikosError::Driver(
                        resp.error.unwrap_or_else(|| "daemon snapshot failed".into()),
                    ));
                }
                if let Some(frame) = resp.binary_frame {
                    write_bytes_output(out_path.as_deref(), &frame)?;
                } else if let Some(text) = resp.text {
                    write_text_output(out_path.as_deref(), &text)?;
                }
                return Ok(());
            }

            if delta {
                return Err(OptikosError::InvalidArgument(
                    "--delta requires a prior snapshot baseline; run `optikos daemon` and pass --daemon".into(),
                ));
            }
            let driver = create_platform_driver()?;
            let snapshot = driver.capture_snapshot(&scope, &snap_opts)?;
            if binary {
                let frame = encode_binary_frame(&snapshot)?;
                write_bytes_output(out_path.as_deref(), &frame)?;
            } else {
                let rendered = encode_snapshot(&snapshot, fmt_opts)?;
                write_text_output(out_path.as_deref(), &rendered)?;
            }
            Ok(())
        }
        Command::Query {
            scope,
            query,
            snap_opts,
            json,
            use_daemon,
            socket,
        } => {
            if use_daemon {
                let rt = build_runtime()?;
                let resp = rt.block_on(daemon::send_request(
                    socket.as_deref(),
                    DaemonCommand::Query {
                        scope,
                        query: query.clone(),
                        snap_opts,
                    },
                ))?;
                if !resp.ok {
                    return Err(OptikosError::Driver(
                        resp.error.unwrap_or_else(|| "daemon query failed".into()),
                    ));
                }
                if let Some(val) = resp.json {
                    let out = serde_json::to_string_pretty(&val)
                        .map_err(|e| OptikosError::Codec(e.to_string()))?;
                    println!("{out}");
                }
                return Ok(());
            }

            let driver = create_platform_driver()?;
            let matches = driver.query_nodes(&scope, &query, &snap_opts)?;
            if json {
                let out = serde_json::to_string_pretty(&matches)
                    .map_err(|e| OptikosError::Codec(e.to_string()))?;
                println!("{out}");
            } else {
                println!("# query=\"{}\" matches={}", query.raw, matches.len());
                for node in &matches {
                    let name_str = node
                        .name
                        .as_deref()
                        .map(|n| format!(" \"{n}\""))
                        .unwrap_or_default();
                    let bounds_str = node
                        .bounds
                        .as_ref()
                        .map(|b| format!(" {b}"))
                        .unwrap_or_default();
                    println!(
                        "@{} {}{} [{}]{} #{:016x}",
                        node.ref_id,
                        node.role,
                        name_str,
                        node.capabilities,
                        bounds_str,
                        node.stable_hash
                    );
                }
            }
            Ok(())
        }
        Command::Act {
            action,
            act_opts,
            json,
            use_daemon,
            socket,
        } => {
            if use_daemon {
                let rt = build_runtime()?;
                let resp = rt.block_on(daemon::send_request(
                    socket.as_deref(),
                    DaemonCommand::Act { action, act_opts },
                ))?;
                if !resp.ok {
                    return Err(OptikosError::Driver(
                        resp.error.unwrap_or_else(|| "daemon act failed".into()),
                    ));
                }
                if let Some(val) = resp.json {
                    let out = serde_json::to_string_pretty(&val)
                        .map_err(|e| OptikosError::Codec(e.to_string()))?;
                    println!("{out}");
                }
                return Ok(());
            }

            let driver = create_platform_driver()?;
            let outcome = driver.execute_action(&action, &act_opts)?;
            if json {
                let out = serde_json::to_string_pretty(&outcome)
                    .map_err(|e| OptikosError::Codec(e.to_string()))?;
                println!("{out}");
            } else {
                match outcome.resolved_target {
                    Some(t) => println!(
                        "status={:?} target=@{} (#{:016x}) elapsed={}ms",
                        outcome.status, t.ref_id, t.stable_hash, outcome.elapsed_ms
                    ),
                    None => println!(
                        "status={:?} elapsed={}ms",
                        outcome.status, outcome.elapsed_ms
                    ),
                }
            }
            Ok(())
        }
        Command::Watch {
            filter,
            max_events,
            use_daemon,
            socket,
        } => {
            if use_daemon {
                let rt = build_runtime()?;
                let resp = rt.block_on(daemon::send_request(
                    socket.as_deref(),
                    DaemonCommand::Watch { filter, max_events },
                ))?;
                if !resp.ok {
                    return Err(OptikosError::Driver(
                        resp.error.unwrap_or_else(|| "daemon watch failed".into()),
                    ));
                }
                if let Some(ev) = resp.event {
                    let line = serde_json::to_string(&ev)
                        .map_err(|e| OptikosError::Codec(e.to_string()))?;
                    println!("{line}");
                }
                return Ok(());
            }

            let driver = create_platform_driver()?;
            let stream = driver.subscribe_events(filter)?;
            let mut count: usize = 0;
            let stdout = io::stdout();
            let mut out = stdout.lock();

            loop {
                if let Some(limit) = max_events {
                    if count >= limit {
                        break;
                    }
                }
                if let Some(ev) = stream.recv_timeout(Duration::from_millis(250)) {
                    let line = serde_json::to_string(&ev)
                        .map_err(|e| OptikosError::Codec(e.to_string()))?;
                    writeln!(out, "{line}").map_err(|e| OptikosError::Driver(e.to_string()))?;
                    out.flush().map_err(|e| OptikosError::Driver(e.to_string()))?;
                    count += 1;
                }
            }
            Ok(())
        }
        Command::Mcp { sse, bind } => {
            if sse {
                let driver = create_platform_driver()?;
                let rt = build_runtime()?;
                rt.block_on(mcp_sse::run_mcp_sse(&bind, driver, handle_mcp_rpc))
            } else {
                run_mcp_stdio_server()
            }
        }
    }
}

/// Writes raw binary output either to a file on disk or directly to `stdout`.
///
/// When `out_path` is provided, creates or overwrites the target file with `bytes`.
/// Otherwise, locks `stdout`, writes the complete byte slice, and flushes the buffer.
///
/// # Inputs
/// - `out_path`: Optional filesystem path to write the binary payload to. When `None`,
///   output is streamed to `stdout`.
/// - `bytes`: Raw byte slice (such as an encoded binary snapshot frame) to emit.
///
/// # Returns
/// - `Ok(())` once all bytes have been written and flushed.
///
/// # Errors
/// - Returns [`OptikosError::Driver`] if writing to the file fails or if writing/flushing
///   `stdout` returns an I/O error.
fn write_bytes_output(out_path: Option<&str>, bytes: &[u8]) -> OptikosResult<()> {
    if let Some(path) = out_path {
        fs::write(path, bytes)
            .map_err(|e| OptikosError::Driver(format!("failed to write snapshot to '{path}': {e}")))
    } else {
        let stdout = io::stdout();
        let mut out = stdout.lock();
        out.write_all(bytes)
            .map_err(|e| OptikosError::Driver(e.to_string()))?;
        out.flush().map_err(|e| OptikosError::Driver(e.to_string()))
    }
}

/// Writes UTF-8 text output either to a file on disk or directly to `stdout`.
///
/// When `out_path` is provided, creates or overwrites the target file with the UTF-8
/// byte representation of `text`. Otherwise, prints `text` to `stdout`.
///
/// # Inputs
/// - `out_path`: Optional filesystem path to write the text payload to. When `None`,
///   output is printed to `stdout`.
/// - `text`: UTF-8 string slice (such as a rendered snapshot or JSON payload) to emit.
///
/// # Returns
/// - `Ok(())` when the text is successfully written or printed.
///
/// # Errors
/// - Returns [`OptikosError::Driver`] if writing to the specified file fails.
fn write_text_output(out_path: Option<&str>, text: &str) -> OptikosResult<()> {
    if let Some(path) = out_path {
        fs::write(path, text.as_bytes())
            .map_err(|e| OptikosError::Driver(format!("failed to write snapshot to '{path}': {e}")))
    } else {
        print!("{text}");
        Ok(())
    }
}

/// Runs the Model Context Protocol (MCP) JSON-RPC 2.0 server over `stdio`.
///
/// Initializes the host platform driver and enters a blocking line-by-line loop reading
/// newline-delimited JSON-RPC requests from `stdin`. Blank lines are skipped, malformed
/// JSON emits a `-32700` parse error response, and notification messages (where `id` is
/// null and `method` starts with `"notifications/"`) are silently ignored. All other
/// requests are delegated to [`handle_mcp_rpc`] and their serialized JSON responses are
/// written and flushed to `stdout`.
///
/// # Inputs
/// - None directly; consumes newline-delimited JSON-RPC 2.0 frames from `stdin`.
///
/// # Returns
/// - `Ok(())` when `stdin` reaches EOF cleanly.
///
/// # Errors
/// - Returns [`OptikosError::Driver`] if platform driver initialization fails, reading
///   from `stdin` encounters an I/O error, or writing/flushing responses to `stdout` fails.
fn run_mcp_stdio_server() -> OptikosResult<()> {
    let driver = create_platform_driver()?;
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();

    for line_res in stdin.lock().lines() {
        let line = line_res.map_err(|e| OptikosError::Driver(format!("stdin read error: {e}")))?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let err_resp = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("Parse error: {e}") }
                });
                let _ = writeln!(out, "{err_resp}");
                let _ = out.flush();
                continue;
            }
        };

        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let method = req.get("method").and_then(Value::as_str).unwrap_or("");
        if id.is_null() && method.starts_with("notifications/") {
            continue;
        }

        let response = handle_mcp_rpc(driver.as_ref(), &req);
        writeln!(out, "{response}").map_err(|e| OptikosError::Driver(e.to_string()))?;
        out.flush().map_err(|e| OptikosError::Driver(e.to_string()))?;
    }

    Ok(())
}

/// Dispatches a single Model Context Protocol (MCP) JSON-RPC 2.0 request to the appropriate handler.
///
/// Extracts the request `id` and `method` fields and routes supported methods:
/// - `"initialize"`: Returns the MCP protocol version (`"2024-11-05"`), tool capabilities,
///   and `optikos` server metadata (name and package version).
/// - `"tools/list"`: Returns the JSON schema definitions for the four exposed MCP tools:
///   `desktop_snapshot`, `desktop_query`, `desktop_act`, and `desktop_watch`.
/// - `"tools/call"`: Delegates execution of the requested tool to [`handle_mcp_tool_call`].
/// - Any unrecognized method produces a JSON-RPC `-32601` ("Method not found") error object.
///
/// # Inputs
/// - `driver`: Reference to the active [`PlatformDriver`] implementation used when executing tool calls.
/// - `req`: Parsed JSON-RPC 2.0 request payload containing `id`, `method`, and optional `params`.
///
/// # Returns
/// - A [`serde_json::Value`] representing the JSON-RPC 2.0 response object containing either
///   a `result` payload or an `error` object, echoed with the caller's `id` (or `null` if absent).
fn handle_mcp_rpc(driver: &dyn PlatformDriver, req: &Value) -> Value {
    let id = req.get("id").cloned().unwrap_or(Value::Null);
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");

    match method {
        "initialize" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": { "tools": {} },
                "serverInfo": {
                    "name": "optikos",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        }),
        "tools/list" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "tools": [
                    {
                        "name": "desktop_snapshot",
                        "description": "Capture a normalized semantic UI tree of the active window or desktop in CompactDsl format.",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "scope": { "type": "string", "enum": ["active", "desktop"], "default": "active" },
                                "interactive_only": { "type": "boolean", "default": false },
                                "max_tokens": { "type": "integer", "default": 2048 }
                            }
                        }
                    },
                    {
                        "name": "desktop_query",
                        "description": "Find UI controls matching a SelectorQuery DSL expression (e.g. 'role=Button && name~=\"Save\"').",
                        "inputSchema": {
                            "type": "object",
                            "required": ["selector"],
                            "properties": {
                                "selector": { "type": "string" },
                                "scope": { "type": "string", "enum": ["active", "desktop"], "default": "active" }
                            }
                        }
                    },
                    {
                        "name": "desktop_act",
                        "description": "Execute a deterministic UI action (click, set_text, toggle, select, focus, key) on a target (@ref, #hash, or selector).",
                        "inputSchema": {
                            "type": "object",
                            "required": ["verb"],
                            "properties": {
                                "verb": { "type": "string", "enum": ["click", "double_click", "right_click", "set_text", "toggle", "select", "focus"] },
                                "target": { "type": "string" },
                                "text": { "type": "string" }
                            }
                        }
                    },
                    {
                        "name": "desktop_watch",
                        "description": "Collect real-time OS accessibility events for a bounded duration or event count.",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "max_events": { "type": "integer", "default": 10 },
                                "timeout_ms": { "type": "integer", "default": 2000 },
                                "pid": { "type": "integer" }
                            }
                        }
                    }
                ]
            }
        }),
        "tools/call" => handle_mcp_tool_call(driver, &id, req.get("params")),
        _ => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32601, "message": format!("Method not found: {method}") }
        }),
    }
}

/// Executes an MCP `tools/call` request against the active [`PlatformDriver`] and formats the
/// outcome as a JSON-RPC 2.0 tool result payload.
///
/// Extracts the tool `name` and optional `arguments` object from `params`, dispatches to the
/// matching tool handler, and wraps either the resulting text or a formatted error message inside
/// the MCP `content` array with the appropriate `isError` flag:
/// - `"desktop_snapshot"`: Captures a semantic UI snapshot of the active window (default) or
///   entire desktop with optional `interactive_only` filtering and `max_tokens` budgeting,
///   encoded in [`OutputFormat::CompactDsl`] with bounds and hashes included.
/// - `"desktop_query"`: Parses a `selector` expression via [`SelectorQuery::parse`], queries
///   matching UI nodes within the specified `scope`, and returns pretty-printed JSON.
/// - `"desktop_act"`: Parses the `target` via [`NodeTarget::parse`], constructs the requested
///   [`Action`] (`click`, `double_click`, `right_click`, `set_text` with `clear_first: true`,
///   `toggle`, `select`, or `focus`), executes it, and returns the pretty-printed outcome JSON.
/// - `"desktop_watch"`: Subscribes to OS accessibility events filtered by optional `pid`,
///   collecting up to `max_events` (default `10`, clamped to `1..=512`) within `timeout_ms`
///   (default `2000`, clamped to `50..=10000`), and returns the collected events as pretty-printed JSON.
///
/// # Inputs
/// - `driver`: Reference to the active [`PlatformDriver`] used to perform UI inspection,
///   actuation, and event subscription.
/// - `id`: JSON-RPC 2.0 request identifier echoed in the response envelope.
/// - `params`: Optional JSON object expected to contain `name` (tool identifier string) and
///   optional `arguments` (tool-specific parameter object).
///
/// # Returns
/// - A [`serde_json::Value`] representing the JSON-RPC 2.0 response containing `result.content`
///   with a single `"text"` entry and `result.isError`:
///   - `isError: false` when the tool executes successfully.
///   - `isError: true` with `"error[<code>]: <message>"` when parsing, validation, driver
///     execution, or JSON serialization fails (including unknown tool names or action verbs).
fn handle_mcp_tool_call(driver: &dyn PlatformDriver, id: &Value, params: Option<&Value>) -> Value {
    let tool_name = params
        .and_then(|p| p.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let args = params.and_then(|p| p.get("arguments"));

    let res: OptikosResult<String> = match tool_name {
        "desktop_snapshot" => {
            let scope = match args.and_then(|a| a.get("scope")).and_then(Value::as_str) {
                Some("desktop") => CaptureScope::Desktop,
                _ => CaptureScope::ActiveWindow,
            };
            let interactive_only = args
                .and_then(|a| a.get("interactive_only"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let max_tokens = args
                .and_then(|a| a.get("max_tokens"))
                .and_then(Value::as_u64)
                .map(|n| n as usize);

            let snap_opts = SnapshotOptions {
                interactive_only,
                ..SnapshotOptions::default()
            };
            let fmt_opts = FormatOptions {
                format: OutputFormat::CompactDsl,
                include_bounds: true,
                include_hashes: true,
                max_tokens,
            };
            driver
                .capture_snapshot(&scope, &snap_opts)
                .and_then(|s| encode_snapshot(&s, fmt_opts))
        }
        "desktop_query" => {
            let sel_str = args
                .and_then(|a| a.get("selector"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let scope = match args.and_then(|a| a.get("scope")).and_then(Value::as_str) {
                Some("desktop") => CaptureScope::Desktop,
                _ => CaptureScope::ActiveWindow,
            };
            SelectorQuery::parse(sel_str)
                .and_then(|q| driver.query_nodes(&scope, &q, &SnapshotOptions::default()))
                .and_then(|nodes| {
                    serde_json::to_string_pretty(&nodes)
                        .map_err(|e| OptikosError::Codec(e.to_string()))
                })
        }
        "desktop_act" => {
            let verb = args
                .and_then(|a| a.get("verb"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let target_str = args
                .and_then(|a| a.get("target"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let text_val = args
                .and_then(|a| a.get("text"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();

            NodeTarget::parse(target_str).and_then(|target| {
                let action = match verb {
                    "click" => Action::Click { target },
                    "double_click" => Action::DoubleClick { target },
                    "right_click" => Action::RightClick { target },
                    "set_text" => Action::SetText {
                        target,
                        text: text_val,
                        clear_first: true,
                        entry_mode: Default::default(),
                    },
                    "toggle" => Action::Toggle {
                        target,
                        desired_state: None,
                    },
                    "select" => Action::Select { target },
                    "focus" => Action::Focus { target },
                    other => {
                        return Err(OptikosError::InvalidArgument(format!(
                            "unknown MCP action verb '{other}'"
                        )));
                    }
                };
                driver
                    .execute_action(&action, &ActionOptions::default())
                    .and_then(|outcome| {
                        serde_json::to_string_pretty(&outcome)
                            .map_err(|e| OptikosError::Codec(e.to_string()))
                    })
            })
        }
        "desktop_watch" => {
            let max_events = args
                .and_then(|a| a.get("max_events"))
                .and_then(Value::as_u64)
                .map(|n| n as usize)
                .unwrap_or(10)
                .clamp(1, 512);
            let timeout_ms = args
                .and_then(|a| a.get("timeout_ms"))
                .and_then(Value::as_u64)
                .unwrap_or(2_000)
                .clamp(50, 10_000);
            let pid = args
                .and_then(|a| a.get("pid"))
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok());

            let filter = EventFilter {
                pid,
                ..EventFilter::default()
            };
            driver.subscribe_events(filter).and_then(|stream| {
                let deadline = Instant::now() + Duration::from_millis(timeout_ms);
                let mut events = Vec::new();
                while events.len() < max_events {
                    let now = Instant::now();
                    if now >= deadline {
                        break;
                    }
                    let wait = (deadline - now).min(Duration::from_millis(200));
                    if let Some(ev) = stream.recv_timeout(wait) {
                        events.push(ev);
                    }
                }
                serde_json::to_string_pretty(&events)
                    .map_err(|e| OptikosError::Codec(e.to_string()))
            })
        }
        other => Err(OptikosError::InvalidArgument(format!(
            "unknown MCP tool '{other}'"
        ))),
    };

    match res {
        Ok(text) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "content": [{ "type": "text", "text": text }],
                "isError": false
            }
        }),
        Err(err) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "content": [{ "type": "text", "text": format!("error[{}]: {err}", err.status_code()) }],
                "isError": true
            }
        }),
    }
}

/// Unit tests verifying CLI argument parsing and command construction for `optikos`.
#[cfg(test)]
mod tests {
    use super::*;

    /// Verifies that [`parse_cli_args`] correctly parses `snapshot`, `query`, and `act`
    /// subcommands into their corresponding [`Command`] variants.
    ///
    /// Covers three representative CLI invocations:
    /// - `snapshot` with `--scope desktop`, `--interactive-only`, and `--max-tokens 1024`.
    /// - `query` with a quoted compound selector expression (`role=Button && name~="Save"`).
    /// - `act` with the `set-text` verb, a node reference target (`@14`), text payload, and
    ///   `--mode keys`.
    ///
    /// # Inputs
    /// - None.
    ///
    /// # Returns
    /// - `()` if all three argument sets parse without error and match the expected
    ///   [`Command::Snapshot`], [`Command::Query`], and [`Command::Act`] variants.
    ///
    /// # Panics
    /// - Panics if [`parse_cli_args`] returns an `Err` or produces an unexpected [`Command`] variant.
    #[test]
    fn parses_cli_snapshot_query_and_act_commands() {
        let cmd = parse_cli_args([
            "optikos".into(),
            "snapshot".into(),
            "--scope".into(),
            "desktop".into(),
            "--interactive-only".into(),
            "--max-tokens".into(),
            "1024".into(),
        ])
            .unwrap();
        assert!(matches!(cmd, Command::Snapshot { .. }));

        let q = parse_cli_args([
            "optikos".into(),
            "query".into(),
            r#"role=Button && name~="Save""#.into(),
        ])
            .unwrap();
        assert!(matches!(q, Command::Query { .. }));

        let act = parse_cli_args([
            "optikos".into(),
            "act".into(),
            "set-text".into(),
            "@14".into(),
            "hello world".into(),
            "--mode".into(),
            "keys".into(),
        ])
            .unwrap();
        assert!(matches!(act, Command::Act { .. }));
    }
}