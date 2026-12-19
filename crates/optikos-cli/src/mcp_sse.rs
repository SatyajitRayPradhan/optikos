use std::sync::Arc;

use optikos_core::driver::PlatformDriver;
use optikos_core::error::{OptikosError, OptikosResult};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, Mutex};

/// Minimal HTTP/SSE server exposing:
/// - `GET /sse`: Server-Sent Events stream advertising `/message`
/// - `POST /message`: JSON-RPC 2.0 handler routed into `handler`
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