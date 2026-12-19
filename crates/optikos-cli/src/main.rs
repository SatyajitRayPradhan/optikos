pub mod args;
pub mod daemon;
pub mod dispatch;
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

fn build_runtime() -> OptikosResult<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| OptikosError::Driver(format!("failed to initialize tokio runtime: {e}")))
}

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

fn write_text_output(out_path: Option<&str>, text: &str) -> OptikosResult<()> {
    if let Some(path) = out_path {
        fs::write(path, text.as_bytes())
            .map_err(|e| OptikosError::Driver(format!("failed to write snapshot to '{path}': {e}")))
    } else {
        print!("{text}");
        Ok(())
    }
}

/// Minimal Model Context Protocol (MCP) JSON-RPC 2.0 server over `stdio` (SPEC §9.4.A).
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

/// Shared JSON-RPC 2.0 dispatcher used by both `stdio` and `SSE` MCP transports.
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

#[cfg(test)]
mod tests {
    use super::*;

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