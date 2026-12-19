use std::sync::Arc;
use std::time::Duration;

use optikos_core::action::{Action, ActionOptions};
use optikos_core::codec::{encode_binary_frame, encode_delta, encode_snapshot, FormatOptions};
use optikos_core::diff::{compute_delta, SnapshotDelta, DEFAULT_FULL_SYNC_THRESHOLD};
use optikos_core::driver::PlatformDriver;
use optikos_core::error::{OptikosError, OptikosResult};
use optikos_core::event::{EventFilter, UiEvent};
use optikos_core::query::SelectorQuery;
use optikos_core::snapshot::{CaptureScope, SnapshotOptions, UiSnapshot};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::Mutex;

/// Format tag for JSON-encoded daemon IPC frames.
pub const FRAME_TAG_JSON: u8 = 1;

/// Maximum permitted IPC frame payload (16 MiB).
pub const MAX_IPC_FRAME_BYTES: usize = 16 * 1024 * 1024;

/// Default local IPC endpoint path for the current OS.
#[must_use]
pub fn default_socket_path() -> String {
    #[cfg(windows)]
    {
        r"\\.\pipe\optikos-daemon".to_owned()
    }
    #[cfg(not(windows))]
    {
        if let Ok(runtime_dir) = std::env::var("XDG_RUNTIME_DIR") {
            return format!("{runtime_dir}/optikos.sock");
        }
        format!("/tmp/optikos-{}.sock", std::process::id())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonRequest {
    pub request_id: u64,
    pub payload: DaemonCommand,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum DaemonCommand {
    Ping,
    Snapshot {
        scope: CaptureScope,
        snap_opts: SnapshotOptions,
        fmt_opts: FormatOptions,
        binary: bool,
        delta: bool,
    },
    Query {
        scope: CaptureScope,
        query: SelectorQuery,
        snap_opts: SnapshotOptions,
    },
    Act {
        action: Action,
        act_opts: ActionOptions,
    },
    Watch {
        filter: EventFilter,
        max_events: Option<usize>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonResponse {
    pub request_id: u64,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_frame: Option<Vec<u8>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub json: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<UiEvent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default)]
    pub done: bool,
}

struct DaemonState {
    driver: Box<dyn PlatformDriver>,
    last_snapshot: Option<UiSnapshot>,
}

async fn write_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    format_tag: u8,
    payload: &[u8],
) -> OptikosResult<()> {
    if payload.len() > MAX_IPC_FRAME_BYTES {
        return Err(OptikosError::InvalidArgument(format!(
            "IPC frame size {} exceeds maximum {}",
            payload.len(),
            MAX_IPC_FRAME_BYTES
        )));
    }
    let len = payload.len() as u32;
    writer
        .write_all(&len.to_le_bytes())
        .await
        .map_err(|e| OptikosError::Driver(format!("IPC write length failed: {e}")))?;
    writer
        .write_u8(format_tag)
        .await
        .map_err(|e| OptikosError::Driver(format!("IPC write tag failed: {e}")))?;
    writer
        .write_all(payload)
        .await
        .map_err(|e| OptikosError::Driver(format!("IPC write payload failed: {e}")))?;
    writer
        .flush()
        .await
        .map_err(|e| OptikosError::Driver(format!("IPC flush failed: {e}")))
}

async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R) -> OptikosResult<Option<(u8, Vec<u8>)>> {
    let mut len_buf = [0u8; 4];
    match reader.read_exact(&mut len_buf).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(OptikosError::Driver(format!("IPC read length failed: {e}"))),
    }
    let len = u32::from_le_bytes(len_buf) as usize;
    if len > MAX_IPC_FRAME_BYTES {
        return Err(OptikosError::Driver(format!(
            "incoming IPC frame size {len} exceeds maximum {MAX_IPC_FRAME_BYTES}"
        )));
    }
    let tag = reader
        .read_u8()
        .await
        .map_err(|e| OptikosError::Driver(format!("IPC read tag failed: {e}")))?;
    let mut buf = vec![0u8; len];
    reader
        .read_exact(&mut buf)
        .await
        .map_err(|e| OptikosError::Driver(format!("IPC read payload failed: {e}")))?;
    Ok(Some((tag, buf)))
}

async fn send_json_response<W: AsyncWrite + Unpin>(
    writer: &mut W,
    resp: &DaemonResponse,
) -> OptikosResult<()> {
    let bytes = serde_json::to_vec(resp)
        .map_err(|e| OptikosError::Driver(format!("failed to serialize daemon response: {e}")))?;
    write_frame(writer, FRAME_TAG_JSON, &bytes).await
}

fn encode_snap_response(
    request_id: u64,
    snap: &UiSnapshot,
    fmt_opts: FormatOptions,
    binary: bool,
) -> DaemonResponse {
    if binary {
        match encode_binary_frame(snap) {
            Ok(frame) => DaemonResponse {
                request_id,
                ok: true,
                text: None,
                binary_frame: Some(frame),
                json: None,
                event: None,
                error: None,
                done: true,
            },
            Err(e) => err_resp(request_id, e),
        }
    } else {
        match encode_snapshot(snap, fmt_opts) {
            Ok(text) => DaemonResponse {
                request_id,
                ok: true,
                text: Some(text),
                binary_frame: None,
                json: None,
                event: None,
                error: None,
                done: true,
            },
            Err(e) => err_resp(request_id, e),
        }
    }
}

fn encode_delta_response(
    request_id: u64,
    delta: &SnapshotDelta,
    fmt_opts: FormatOptions,
    binary: bool,
) -> DaemonResponse {
    if binary {
        match encode_binary_frame(delta) {
            Ok(frame) => DaemonResponse {
                request_id,
                ok: true,
                text: None,
                binary_frame: Some(frame),
                json: None,
                event: None,
                error: None,
                done: true,
            },
            Err(e) => err_resp(request_id, e),
        }
    } else {
        match encode_delta(delta, fmt_opts) {
            Ok(text) => DaemonResponse {
                request_id,
                ok: true,
                text: Some(text),
                binary_frame: None,
                json: None,
                event: None,
                error: None,
                done: true,
            },
            Err(e) => err_resp(request_id, e),
        }
    }
}

async fn handle_client<S>(stream: S, state: Arc<Mutex<DaemonState>>) -> OptikosResult<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (mut reader, mut writer) = tokio::io::split(stream);

    while let Some((_tag, raw)) = read_frame(&mut reader).await? {
        let req: DaemonRequest = match serde_json::from_slice(&raw) {
            Ok(r) => r,
            Err(err) => {
                let resp = DaemonResponse {
                    request_id: 0,
                    ok: false,
                    text: None,
                    binary_frame: None,
                    json: None,
                    event: None,
                    error: Some(format!("invalid daemon request: {err}")),
                    done: true,
                };
                send_json_response(&mut writer, &resp).await?;
                continue;
            }
        };

        let request_id = req.request_id;
        match req.payload {
            DaemonCommand::Ping => {
                let resp = DaemonResponse {
                    request_id,
                    ok: true,
                    text: Some("pong".to_owned()),
                    binary_frame: None,
                    json: None,
                    event: None,
                    error: None,
                    done: true,
                };
                send_json_response(&mut writer, &resp).await?;
            }
            DaemonCommand::Snapshot {
                scope,
                snap_opts,
                fmt_opts,
                binary,
                delta,
            } => {
                let mut guard = state.lock().await;
                let resp = match guard.driver.capture_snapshot(&scope, &snap_opts) {
                    Ok(snap) => {
                        let prev = guard.last_snapshot.replace(snap.clone());
                        if delta {
                            if let Some(baseline) = prev.as_ref() {
                                let d = compute_delta(baseline, &snap, DEFAULT_FULL_SYNC_THRESHOLD);
                                if d.full_snapshot_required {
                                    encode_snap_response(request_id, &snap, fmt_opts, binary)
                                } else {
                                    encode_delta_response(request_id, &d, fmt_opts, binary)
                                }
                            } else {
                                encode_snap_response(request_id, &snap, fmt_opts, binary)
                            }
                        } else {
                            encode_snap_response(request_id, &snap, fmt_opts, binary)
                        }
                    }
                    Err(e) => err_resp(request_id, e),
                };
                send_json_response(&mut writer, &resp).await?;
            }
            DaemonCommand::Query {
                scope,
                query,
                snap_opts,
            } => {
                let guard = state.lock().await;
                let resp = match guard.driver.query_nodes(&scope, &query, &snap_opts) {
                    Ok(nodes) => DaemonResponse {
                        request_id,
                        ok: true,
                        text: None,
                        binary_frame: None,
                        json: serde_json::to_value(nodes).ok(),
                        event: None,
                        error: None,
                        done: true,
                    },
                    Err(e) => err_resp(request_id, e),
                };
                send_json_response(&mut writer, &resp).await?;
            }
            DaemonCommand::Act { action, act_opts } => {
                let guard = state.lock().await;
                let resp = match guard.driver.execute_action(&action, &act_opts) {
                    Ok(outcome) => DaemonResponse {
                        request_id,
                        ok: true,
                        text: None,
                        binary_frame: None,
                        json: serde_json::to_value(outcome).ok(),
                        event: None,
                        error: None,
                        done: true,
                    },
                    Err(e) => err_resp(request_id, e),
                };
                send_json_response(&mut writer, &resp).await?;
            }
            DaemonCommand::Watch { filter, max_events } => {
                let stream_res = {
                    let guard = state.lock().await;
                    guard.driver.subscribe_events(filter)
                };
                match stream_res {
                    Ok(events) => {
                        let mut count = 0usize;
                        loop {
                            if let Some(limit) = max_events {
                                if count >= limit {
                                    break;
                                }
                            }
                            if let Some(evt) = events.recv_timeout(Duration::from_millis(200)) {
                                count += 1;
                                let resp = DaemonResponse {
                                    request_id,
                                    ok: true,
                                    text: None,
                                    binary_frame: None,
                                    json: None,
                                    event: Some(evt),
                                    error: None,
                                    done: false,
                                };
                                send_json_response(&mut writer, &resp).await?;
                            } else if max_events.is_some() {
                                continue;
                            }
                        }
                        let done = DaemonResponse {
                            request_id,
                            ok: true,
                            text: None,
                            binary_frame: None,
                            json: None,
                            event: None,
                            error: None,
                            done: true,
                        };
                        send_json_response(&mut writer, &done).await?;
                    }
                    Err(e) => {
                        send_json_response(&mut writer, &err_resp(request_id, e)).await?;
                    }
                }
            }
        }
    }

    Ok(())
}

fn err_resp(request_id: u64, err: OptikosError) -> DaemonResponse {
    DaemonResponse {
        request_id,
        ok: false,
        text: None,
        binary_frame: None,
        json: None,
        event: None,
        error: Some(err.to_string()),
        done: true,
    }
}

/// Runs the persistent local IPC daemon server.
pub async fn run_server(
    driver: Box<dyn PlatformDriver>,
    socket_path: Option<String>,
    idle_timeout_sec: u64,
) -> OptikosResult<()> {
    let path = socket_path.unwrap_or_else(default_socket_path);
    let state = Arc::new(Mutex::new(DaemonState {
        driver,
        last_snapshot: None,
    }));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::remove_file(&path);
        let listener = tokio::net::UnixListener::bind(&path)
            .map_err(|e| OptikosError::Driver(format!("failed to bind UDS '{path}': {e}")))?;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        eprintln!("optikos daemon listening on unix://{path}");

        loop {
            let accept_fut = listener.accept();
            let accepted = if idle_timeout_sec > 0 {
                match tokio::time::timeout(Duration::from_secs(idle_timeout_sec), accept_fut).await
                {
                    Ok(res) => res,
                    Err(_) => {
                        let _ = std::fs::remove_file(&path);
                        return Ok(());
                    }
                }
            } else {
                accept_fut.await
            };

            let (stream, _) = accepted
                .map_err(|e| OptikosError::Driver(format!("UDS accept failed: {e}")))?;
            let state_clone = Arc::clone(&state);
            tokio::spawn(async move {
                let _ = handle_client(stream, state_clone).await;
            });
        }
    }

    #[cfg(windows)]
    {
        use tokio::net::windows::named_pipe::ServerOptions;
        eprintln!("optikos daemon listening on {path}");
        let mut first = true;
        loop {
            let server = ServerOptions::new()
                .first_pipe_instance(first)
                .create(&path)
                .map_err(|e| OptikosError::Driver(format!("failed to create pipe '{path}': {e}")))?;
            first = false;

            let connect_fut = server.connect();
            let connected = if idle_timeout_sec > 0 {
                match tokio::time::timeout(Duration::from_secs(idle_timeout_sec), connect_fut).await
                {
                    Ok(res) => res,
                    Err(_) => return Ok(()),
                }
            } else {
                connect_fut.await
            };

            connected.map_err(|e| OptikosError::Driver(format!("pipe connect failed: {e}")))?;
            let state_clone = Arc::clone(&state);
            tokio::spawn(async move {
                let _ = handle_client(server, state_clone).await;
            });
        }
    }
}

/// Sends a single request to a running daemon and returns the final response.
pub async fn send_request(
    socket_path: Option<&str>,
    command: DaemonCommand,
) -> OptikosResult<DaemonResponse> {
    let path = socket_path
        .map(str::to_owned)
        .unwrap_or_else(default_socket_path);
    let req = DaemonRequest {
        request_id: 1,
        payload: command,
    };
    let req_bytes = serde_json::to_vec(&req)
        .map_err(|e| OptikosError::Driver(format!("failed to serialize daemon request: {e}")))?;

    #[cfg(unix)]
    let mut stream = tokio::net::UnixStream::connect(&path)
        .await
        .map_err(|e| OptikosError::Driver(format!("failed to connect to UDS '{path}': {e}")))?;

    #[cfg(windows)]
    let mut stream = tokio::net::windows::named_pipe::ClientOptions::new()
        .open(&path)
        .map_err(|e| OptikosError::Driver(format!("failed to open pipe '{path}': {e}")))?;

    write_frame(&mut stream, FRAME_TAG_JSON, &req_bytes).await?;
    let Some((_tag, raw)) = read_frame(&mut stream).await? else {
        return Err(OptikosError::Driver("daemon closed connection unexpectedly".into()));
    };
    serde_json::from_slice(&raw)
        .map_err(|e| OptikosError::Driver(format!("failed to decode daemon response: {e}")))
}