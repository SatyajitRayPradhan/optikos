//! Persistent local IPC daemon server and client for the `optikos` CLI.
//!
//! Manages the background process lifecycle, length-prefixed IPC framing, request/response
//! serialization, and baseline snapshot caching used to compute incremental UI deltas
//! across consecutive client invocations.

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

/// Format discriminator tag (`1`) identifying JSON-encoded daemon IPC frame payloads.
pub const FRAME_TAG_JSON: u8 = 1;

/// Maximum permitted payload size, in bytes (16 MiB), for a single daemon IPC frame.
///
/// Enforced during frame encoding and decoding to bound memory allocation and reject
/// malformed or oversized messages.
pub const MAX_IPC_FRAME_BYTES: usize = 16 * 1024 * 1024;

/// Returns the default local IPC endpoint path for the host operating system.
///
/// Selects the platform-appropriate transport location:
/// - **Windows:** Returns the named pipe path `r"\\.\pipe\optikos-daemon"`.
/// - **Unix-like systems:** Returns `"$XDG_RUNTIME_DIR/optikos.sock"` when the
///   `XDG_RUNTIME_DIR` environment variable is set; otherwise falls back to a
///   process-scoped socket path under `"/tmp/optikos-<pid>.sock"`.
///
/// # Inputs
/// - None.
///
/// # Returns
/// - A `String` containing the default named pipe or Unix domain socket path.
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

/// Envelope for a single client-to-daemon IPC request frame.
///
/// Pairs a caller-assigned correlation identifier with the strongly typed command payload
/// to be executed by the background `optikos` daemon.
///
/// # Fields
/// - `request_id`: Correlation identifier echoed back in the matching [`DaemonResponse`].
/// - `payload`: The [`DaemonCommand`] operation requested by the client.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonRequest {
    pub request_id: u64,
    pub payload: DaemonCommand,
}

/// Supported operations accepted by the local `optikos` IPC daemon.
///
/// Serialized with an internally tagged `"cmd"` discriminator in `snake_case`.
///
/// # Variants
/// - `Ping`: Lightweight health check verifying daemon responsiveness.
/// - `Snapshot`: Captures a UI tree for `scope` using `snap_opts` and `fmt_opts`, optionally
///   encoded as a binary wire frame (`binary`) or computed as an incremental diff against the
///   cached baseline snapshot (`delta`).
/// - `Query`: Evaluates `query` against the live UI tree within `scope` using `snap_opts`.
/// - `Act`: Executes a deterministic [`Action`] with the supplied [`ActionOptions`].
/// - `Watch`: Subscribes to OS accessibility events matching `filter`, optionally capped at
///   `max_events`.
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

/// Envelope for a single daemon-to-client IPC response frame.
///
/// Echoes the originating `request_id`, indicates overall success via `ok`, and populates
/// the appropriate result or error field depending on the executed [`DaemonCommand`].
/// Optional fields set to `None` are omitted during serialization.
///
/// # Fields
/// - `request_id`: Correlation identifier matching the originating [`DaemonRequest`].
/// - `ok`: `true` when the command succeeded; `false` when an error occurred.
/// - `text`: Optional UTF-8 text payload (e.g., rendered snapshot or delta output).
/// - `binary_frame`: Optional raw binary wire frame bytes for `--binary` snapshots.
/// - `json`: Optional structured JSON payload for `query` or `act` results.
/// - `event`: Optional [`UiEvent`] yielded by a `watch` request.
/// - `error`: Optional diagnostic message populated when `ok` is `false`.
/// - `done`: Indicates whether this frame concludes the response for the request.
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

/// Shared mutable state held by the running `optikos` daemon server.
///
/// Guards access to the active OS driver and caches the most recent captured snapshot so
/// subsequent `--delta` requests can compute incremental diffs.
///
/// # Fields
/// - `driver`: Heap-allocated [`PlatformDriver`] handling live UI perception, actuation,
///   and event subscriptions.
/// - `last_snapshot`: Most recently captured [`UiSnapshot`] used as the baseline for
///   incremental delta computation, or `None` before the first snapshot.
struct DaemonState {
    driver: Box<dyn PlatformDriver>,
    last_snapshot: Option<UiSnapshot>,
}

/// Writes a single length-prefixed IPC frame to an asynchronous writer.
///
/// Validates that `payload` does not exceed [`MAX_IPC_FRAME_BYTES`], then writes the
/// 4-byte little-endian payload length, the 1-byte `format_tag`, and the raw payload bytes
/// before flushing the stream.
///
/// # Inputs
/// - `writer`: Asynchronous byte sink implementing [`AsyncWrite`] and [`Unpin`].
/// - `format_tag`: 1-byte format discriminator identifying the payload encoding (for example,
///   [`FRAME_TAG_JSON`]).
/// - `payload`: Raw frame body bytes to transmit.
///
/// # Returns
/// - `Ok(())` once the header, payload, and flush complete successfully.
///
/// # Errors
/// - Returns [`OptikosError::InvalidArgument`] if `payload.len()` exceeds
///   [`MAX_IPC_FRAME_BYTES`].
/// - Returns [`OptikosError::Driver`] if writing the length prefix, format tag, payload, or
///   flushing the writer fails.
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

/// Reads a single length-prefixed IPC frame from an asynchronous reader.
///
/// Reads the 4-byte little-endian length prefix, verifies it does not exceed
/// [`MAX_IPC_FRAME_BYTES`], reads the 1-byte format tag, and then reads the exact payload
/// length into a newly allocated buffer.
///
/// # Inputs
/// - `reader`: Asynchronous byte source implementing [`AsyncRead`] and [`Unpin`].
///
/// # Returns
/// - `Ok(Some((tag, payload)))` containing the format discriminator byte and frame body.
/// - `Ok(None)` if the stream reaches EOF cleanly while reading the length prefix.
///
/// # Errors
/// - Returns [`OptikosError::Driver`] if the incoming length exceeds
///   [`MAX_IPC_FRAME_BYTES`] or if any read operation fails (other than EOF at the frame
///   boundary).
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

/// Serializes a [`DaemonResponse`] as JSON and transmits it as a framed IPC message.
///
/// Encodes `resp` to compact JSON bytes using `serde_json` and forwards the result to
/// [`write_frame`] with [`FRAME_TAG_JSON`].
///
/// # Inputs
/// - `writer`: Asynchronous byte sink implementing [`AsyncWrite`] and [`Unpin`].
/// - `resp`: Reference to the [`DaemonResponse`] envelope to serialize and send.
///
/// # Returns
/// - `Ok(())` once the framed JSON response has been written and flushed.
///
/// # Errors
/// - Returns [`OptikosError::Driver`] if JSON serialization fails or if [`write_frame`]
///   returns an error.
async fn send_json_response<W: AsyncWrite + Unpin>(
    writer: &mut W,
    resp: &DaemonResponse,
) -> OptikosResult<()> {
    let bytes = serde_json::to_vec(resp)
        .map_err(|e| OptikosError::Driver(format!("failed to serialize daemon response: {e}")))?;
    write_frame(writer, FRAME_TAG_JSON, &bytes).await
}

/// Encodes a captured [`UiSnapshot`] into a terminal [`DaemonResponse`].
///
/// When `binary` is `true`, serializes the snapshot as a binary wire frame via
/// [`encode_binary_frame`] and populates `binary_frame`. Otherwise, renders the snapshot
/// as text via [`encode_snapshot`] using `fmt_opts` and populates `text`. Any encoding
/// failure is converted into an error response via `err_resp`.
///
/// # Inputs
/// - `request_id`: Correlation identifier echoed from the originating [`DaemonRequest`].
/// - `snap`: Reference to the captured [`UiSnapshot`] to encode.
/// - `fmt_opts`: Text formatting options applied when `binary` is `false`.
/// - `binary`: When `true`, emits a binary wire frame instead of text output.
///
/// # Returns
/// - A [`DaemonResponse`] with `done: true` containing either the encoded payload (`ok: true`)
///   or a formatted error message (`ok: false`).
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

/// Encodes an incremental [`SnapshotDelta`] into a terminal [`DaemonResponse`].
///
/// When `binary` is `true`, serializes the delta as a binary wire frame via
/// [`encode_binary_frame`] and populates `binary_frame`. Otherwise, renders the delta as
/// text via [`encode_delta`] using `fmt_opts` and populates `text`. Any encoding failure
/// is converted into an error response via `err_resp`.
///
/// # Inputs
/// - `request_id`: Correlation identifier echoed from the originating [`DaemonRequest`].
/// - `delta`: Reference to the computed [`SnapshotDelta`] to encode.
/// - `fmt_opts`: Text formatting options applied when `binary` is `false`.
/// - `binary`: When `true`, emits a binary wire frame instead of text output.
///
/// # Returns
/// - A [`DaemonResponse`] with `done: true` containing either the encoded delta payload
///   (`ok: true`) or a formatted error message (`ok: false`).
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

/// Serves a single connected daemon IPC client over an asynchronous bidirectional stream.
///
/// Splits `stream` into read/write halves and loops over incoming length-prefixed JSON
/// frames via [`read_frame`] until EOF. Each frame is deserialized as a [`DaemonRequest`]
/// and dispatched to the matching [`DaemonCommand`] handler:
/// - `Ping`: Immediately replies with `"pong"`.
/// - `Snapshot`: Locks `state`, captures a [`UiSnapshot`], and updates `last_snapshot`.
///   When `delta` is `true` and a prior baseline exists, computes a [`SnapshotDelta`]
///   using [`DEFAULT_FULL_SYNC_THRESHOLD`]; emits the delta via [`encode_delta_response`]
///   unless `full_snapshot_required` is set, in which case it falls back to
///   [`encode_snap_response`].
/// - `Query`: Locks `state`, evaluates `query` via `query_nodes`, and returns the matching
///   nodes in `json`.
/// - `Act`: Locks `state`, executes `action` via `execute_action`, and returns the outcome
///   in `json`.
/// - `Watch`: Locks `state` briefly to subscribe to OS accessibility events, then streams
///   matching events as individual [`DaemonResponse`] frames with `done: false` until
///   `max_events` is reached, followed by a terminal frame with `done: true`.
///
/// Malformed JSON payloads return an error [`DaemonResponse`] with `request_id: 0` without
/// terminating the client loop.
///
/// # Inputs
/// - `stream`: Connected bidirectional IPC stream implementing [`AsyncRead`], [`AsyncWrite`],
///   and [`Unpin`].
/// - `state`: Shared [`DaemonState`] protected by an async [`Mutex`].
///
/// # Returns
/// - `Ok(())` when the client closes the connection cleanly at a frame boundary.
///
/// # Errors
/// - Returns [`OptikosError`] if reading a frame from the stream or writing a serialized
///   JSON response fails.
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

/// Constructs a terminal error [`DaemonResponse`] from an [`OptikosError`].
///
/// Sets `ok` to `false`, populates `error` with the formatted error message via
/// `Display`, marks `done` as `true`, and leaves all payload fields as `None`.
///
/// # Inputs
/// - `request_id`: Correlation identifier echoed from the originating [`DaemonRequest`].
/// - `err`: The [`OptikosError`] describing the failure.
///
/// # Returns
/// - A [`DaemonResponse`] ready to be serialized and transmitted to the client.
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

/// Starts the persistent local IPC daemon server and accepts incoming client connections.
///
/// Resolves the endpoint path from `socket_path` (falling back to [`default_socket_path`]),
/// wraps `driver` inside a shared [`DaemonState`] mutex, and binds a platform-specific IPC
/// listener:
/// - **Unix-like systems:** Removes any stale socket file at `path`, binds a
///   [`tokio::net::UnixListener`], restricts socket file permissions to `0o600`, and spawns
///   a [`handle_client`] task for each accepted connection. Removes the socket file before
///   returning on idle timeout.
/// - **Windows:** Creates a sequence of named pipe server instances via
///   [`tokio::net::windows::named_pipe::ServerOptions`] (marking only the first instance with
///   `first_pipe_instance(true)`), awaits each client connection, and spawns a
///   [`handle_client`] task per connection.
///
/// When `idle_timeout_sec` is greater than `0`, waiting for the next client connection is
/// bounded by that duration; if it elapses without a new connection, the server exits
/// cleanly with `Ok(())`.
///
/// # Inputs
/// - `driver`: Heap-allocated [`PlatformDriver`] shared across all connected clients.
/// - `socket_path`: Optional override for the Unix domain socket or Windows named pipe path.
/// - `idle_timeout_sec`: Inactivity timeout in seconds before shutting down (`0` disables
///   automatic termination).
///
/// # Returns
/// - `Ok(())` if the server shuts down cleanly after exceeding `idle_timeout_sec`.
///
/// # Errors
/// - Returns [`OptikosError::Driver`] if binding the Unix socket, creating a Windows named
///   pipe instance, accepting a connection, or connecting a pipe client fails.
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


/// Connects to a running local `optikos` daemon, sends a single command, and awaits its
/// response.
///
/// Resolves the IPC endpoint path from `socket_path` (falling back to
/// [`default_socket_path`]), wraps `command` in a [`DaemonRequest`] with `request_id: 1`,
/// serializes it as JSON, and connects over the platform-appropriate transport:
/// - **Unix-like systems:** Connects to a [`tokio::net::UnixStream`] at `path`.
/// - **Windows:** Opens a named pipe client via
///   [`tokio::net::windows::named_pipe::ClientOptions`] at `path`.
///
/// Transmits the payload via [`write_frame`] using [`FRAME_TAG_JSON`], reads a single
/// response frame via [`read_frame`], and deserializes it into a [`DaemonResponse`].
///
/// # Inputs
/// - `socket_path`: Optional override for the Unix domain socket or Windows named pipe path.
/// - `command`: The [`DaemonCommand`] payload to execute on the daemon.
///
/// # Returns
/// - `Ok(DaemonResponse)` containing the deserialized response frame from the daemon.
///
/// # Errors
/// - Returns [`OptikosError::Driver`] if serializing the request fails, if connecting to
///   the Unix socket or opening the Windows named pipe fails, if frame I/O fails, if the
///   daemon closes the connection before sending a response, or if deserializing the
///   response JSON fails.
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