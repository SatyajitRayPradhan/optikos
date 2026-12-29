//! Minimal HTTP and Server-Sent Events (SSE) transport for the `optikos` MCP server.
//!
//! Exposes a lightweight Model Context Protocol (MCP) endpoint over TCP, pairing a
//! `GET /sse` event stream with a `POST /message` JSON-RPC 2.0 handler so remote clients
//! can invoke UI perception and actuation commands and receive broadcast responses.

use std::sync::Arc;

use optikos_core::driver::PlatformDriver;
use optikos_core::error::{OptikosError, OptikosResult};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, Mutex};

/// Starts a minimal HTTP/SSE server exposing the `optikos` MCP JSON-RPC 2.0 interface.
///
/// Binds a [`TcpListener`] to `bind_addr`, wraps `driver` in an async [`Mutex`], shares
/// `handler` behind an [`Arc`], and creates a [`broadcast`] channel (capacity `64`) to
/// fan out JSON-RPC responses to connected SSE listeners. Spawns a [`handle_http_conn`]
/// task for each accepted TCP connection.
///
/// Exposed endpoints:
/// - `GET /sse`: Opens a Server-Sent Events stream advertising `/message` via an initial
///   `endpoint` event, then forwards subsequent JSON-RPC responses as `message` events.
/// - `POST /message`: Parses a JSON-RPC 2.0 request body, invokes `handler` with exclusive
///   access to `driver`, broadcasts the serialized response to SSE subscribers, and returns
///   it in the HTTP response body.
///
/// # Inputs
/// - `bind_addr`: Socket address string to bind (for example, `"127.0.0.1:3777"`).
/// - `driver`: Heap-allocated [`PlatformDriver`] shared across incoming requests.
/// - `handler`: Callback executing a parsed JSON-RPC 2.0 request against the active
///   [`PlatformDriver`] and returning the JSON-RPC response payload.
///
/// # Returns
/// - Loops indefinitely handling connections; returns only if binding or accepting a TCP
///   connection fails.
///
/// # Errors
/// - Returns [`OptikosError::Driver`] if binding `bind_addr` or accepting an incoming TCP
///   connection fails.
pub async fn run_mcp_sse<F>(
    bind_addr: &str,
    driver: Box<dyn PlatformDriver>,
    handler: F,
) -> OptikosResult<()>
where
    F: Fn(&dyn PlatformDriver, &serde_json::Value) -> serde_json::Value + Send + Sync + 'static,
{
    let listener = TcpListener::bind(bind_addr)
        .await
        .map_err(|e| OptikosError::Driver(format!("failed to bind MCP SSE on '{bind_addr}': {e}")))?;
    eprintln!("optikos mcp SSE server listening on http://{bind_addr}");

    let driver = Arc::new(Mutex::new(driver));
    let handler = Arc::new(handler);
    let (tx, _) = broadcast::channel::<String>(64);

    loop {
        let (stream, _) = listener
            .accept()
            .await
            .map_err(|e| OptikosError::Driver(format!("SSE accept failed: {e}")))?;
        let driver = Arc::clone(&driver);
        let handler = Arc::clone(&handler);
        let tx = tx.clone();

        tokio::spawn(async move {
            let _ = handle_http_conn(stream, driver, handler, tx).await;
        });
    }
}

/// Handles a single incoming HTTP connection for the MCP SSE server.
///
/// Reads up to 64 KiB from `stream`, parses the HTTP request line (method and path), and
/// routes the connection:
/// - `GET /sse`: Subscribes to `tx`, writes `text/event-stream` headers along with the
///   initial `event: endpoint` / `data: /message` frame, and streams every broadcast
///   message as `event: message` until the client disconnects or writing fails.
/// - `POST /message`: Extracts the body after `\r\n\r\n`, parses it as JSON-RPC 2.0
///   (returning HTTP `400 Bad Request` with JSON-RPC error code `-32700` on parse failure),
///   locks `driver` to invoke `handler`, broadcasts the serialized response via `tx`, and
///   replies with HTTP `200 OK` and `application/json`.
/// - All other methods or paths: Replies with HTTP `404 Not Found`.
///
/// # Inputs
/// - `stream`: Accepted [`TcpStream`] for the HTTP client connection.
/// - `driver`: Shared [`PlatformDriver`] guarded by an async [`Mutex`].
/// - `handler`: Shared JSON-RPC 2.0 dispatch callback.
/// - `tx`: Broadcast channel sender used to fan out JSON-RPC responses to `GET /sse`
///   subscribers.
///
/// # Returns
/// - `Ok(())` when the client closes cleanly (0 bytes read), finishes an HTTP request, or
///   disconnects from the SSE stream.
///
/// # Errors
/// - Returns [`OptikosError::Driver`] if reading from `stream`, writing SSE headers, or
///   writing the HTTP `200 OK` response fails.
async fn handle_http_conn<F>(
    mut stream: TcpStream,
    driver: Arc<Mutex<Box<dyn PlatformDriver>>>,
    handler: Arc<F>,
    tx: broadcast::Sender<String>,
) -> OptikosResult<()>
where
    F: Fn(&dyn PlatformDriver, &serde_json::Value) -> serde_json::Value + Send + Sync + 'static,
{
    let mut buf = vec![0u8; 65_536];
    let n = stream
        .read(&mut buf)
        .await
        .map_err(|e| OptikosError::Driver(format!("HTTP read failed: {e}")))?;
    if n == 0 {
        return Ok(());
    }

    let req_str = String::from_utf8_lossy(&buf[..n]);
    let mut lines = req_str.lines();
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");

    if method == "GET" && path == "/sse" {
        let mut rx = tx.subscribe();
        let headers = concat!(
        "HTTP/1.1 200 OK\r\n",
        "Content-Type: text/event-stream\r\n",
        "Cache-Control: no-cache\r\n",
        "Connection: keep-alive\r\n",
        "\r\n",
        "event: endpoint\ndata: /message\n\n"
        );
        stream
            .write_all(headers.as_bytes())
            .await
            .map_err(|e| OptikosError::Driver(format!("SSE write headers failed: {e}")))?;

        while let Ok(msg) = rx.recv().await {
            let frame = format!("event: message\ndata: {msg}\n\n");
            if stream.write_all(frame.as_bytes()).await.is_err() {
                break;
            }
        }
        return Ok(());
    }

    if method == "POST" && path == "/message" {
        let body = req_str.split("\r\n\r\n").nth(1).unwrap_or("").trim();
        let rpc_req: serde_json::Value = match serde_json::from_str(body) {
            Ok(v) => v,
            Err(err) => {
                let err_body = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": { "code": -32700, "message": format!("parse error: {err}") }
                })
                    .to_string();
                let resp = format!(
                    "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                    err_body.len(),
                    err_body
                );
                let _ = stream.write_all(resp.as_bytes()).await;
                return Ok(());
            }
        };

        let rpc_resp = {
            let guard = driver.lock().await;
            handler(guard.as_ref(), &rpc_req)
        };
        let resp_str = rpc_resp.to_string();
        let _ = tx.send(resp_str.clone());

        let http_resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            resp_str.len(),
            resp_str
        );
        stream
            .write_all(http_resp.as_bytes())
            .await
            .map_err(|e| OptikosError::Driver(format!("HTTP write failed: {e}")))?;
        return Ok(());
    }

    let not_found = "HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\n\r\nNot Found";
    let _ = stream.write_all(not_found.as_bytes()).await;
    Ok(())
}