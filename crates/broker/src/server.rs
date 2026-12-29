//! WebSocket 信令服务：在 TcpListener 上升级 WebSocket，按配对码把报文路由给对端。
//!
//! 同时把 `viewer-web/` 静态页嵌入 broker：浏览器直接打开 broker 地址即可进入
//! 主控页，真机回环测试不需要单独起静态文件服务器。

use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::Poll;

use futures_util::{SinkExt, StreamExt};
use include_dir::{include_dir, Dir};
use pulsar_shared::{Role, SignalErrorCode, SignalingMessage};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;

use crate::hub::{HubError, SignalingHub};

/// 预读了 HTTP 请求头的透传流：先把缓冲的请求头喂给 WebSocket 握手，再透传底层 TCP。
struct HeadStream {
    head: Vec<u8>,
    pos: usize,
    inner: TcpStream,
}

impl AsyncRead for HeadStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        if this.pos < this.head.len() {
            let remaining = &this.head[this.pos..];
            let n = remaining.len().min(buf.remaining());
            buf.put_slice(&remaining[..n]);
            this.pos += n;
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut this.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for HeadStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.get_mut().inner).poll_write(cx, buf)
    }

    fn poll_flush(
        self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }

    fn poll_shutdown(
        self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

/// 编译期嵌入的浏览器主控静态资源（仓库根 `viewer-web/`）。
static VIEWER_DIR: Dir = include_dir!("$CARGO_MANIFEST_DIR/../../viewer-web");

/// 把 URL 路径映射到嵌入目录内的文件名；越界/未知路径返回 `None`。
fn static_rel_path(path: &str) -> Option<&'static str> {
    match path {
        "/" | "/index.html" => Some("index.html"),
        "/app.js" => Some("app.js"),
        "/style.css" => Some("style.css"),
        _ => None,
    }
}

fn content_type(file_name: &str) -> &'static str {
    match file_name.rsplit_once('.') {
        Some((_, "html")) => "text/html; charset=utf-8",
        Some((_, "js")) => "application/javascript; charset=utf-8",
        Some((_, "css")) => "text/css; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// 响应一个嵌入的静态文件；文件缺失回 404。
async fn serve_static(stream: &mut TcpStream, path: &str) -> std::io::Result<()> {
    let rel = match static_rel_path(path) {
        Some(rel) => rel,
        None => {
            let body = "not found";
            let resp = format!(
                "HTTP/1.1 404 Not Found\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(resp.as_bytes()).await?;
            return Ok(());
        }
    };

    let file = match VIEWER_DIR.get_file(rel) {
        Some(file) => file,
        None => {
            let body = "embedded viewer missing";
            let resp = format!(
                "HTTP/1.1 500 Internal Server Error\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(resp.as_bytes()).await?;
            return Ok(());
        }
    };

    let body = file.contents();
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {ty}\r\nContent-Length: {len}\r\nConnection: close\r\nX-Content-Type-Options: nosniff\r\n\r\n",
        ty = content_type(rel),
        len = body.len()
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.write_all(body).await?;
    Ok(())
}

/// 连接级错误。
#[derive(Debug, thiserror::Error)]
pub enum ConnectionError {
    #[error("信令路由错误：{0}")]
    Hub(#[from] HubError),
    #[error("WebSocket 错误：{0}")]
    Ws(#[from] tokio_tungstenite::tungstenite::Error),
    #[error("路径或配对码非法")]
    BadHandshake,
    #[error("连接读写失败：{0}")]
    Io(#[from] std::io::Error),
}

/// 读取 HTTP 请求头（到首个 `\r\n\r\n`）；静态资源与 WS 升级请求都不带请求体。
async fn read_request_head(stream: &mut TcpStream, buf: &mut Vec<u8>) -> std::io::Result<()> {
    let mut chunk = [0u8; 512];
    loop {
        if buf.len() >= 4 && buf[buf.len() - 4..].eq(b"\r\n\r\n") {
            break;
        }
        if buf.len() > 8192 {
            break;
        }
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    Ok(())
}

/// 从请求首行解析目标路径与查询串：`METHOD /path?query HTTP/1.1`。
fn parse_request_target(head: &[u8]) -> (String, String) {
    let text = String::from_utf8_lossy(head);
    let first = text.lines().next().unwrap_or_default();
    let mut parts = first.split_whitespace();
    let _method = parts.next();
    let target = parts.next().unwrap_or("/");
    match target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (target.to_string(), String::new()),
    }
}

/// 启动信令服务，阻塞直到退出。
pub async fn serve(addr: SocketAddr, hub: Arc<SignalingHub>) -> std::io::Result<()> {
    let listener = TcpListener::bind(addr).await?;
    tracing::info!(%addr, "pulsar-broker 信令监听中");

    loop {
        let (stream, peer_addr) = listener.accept().await?;
        let hub = hub.clone();
        tokio::spawn(async move {
            if let Err(e) = handle(stream, hub).await {
                tracing::debug!(?e, peer = %peer_addr, "信令连接结束");
            }
        });
    }
}

/// 解析握手路径：`/ws/agent?code=XXXX` 或 `/ws/viewer?code=XXXX`。
fn parse_endpoint(path: &str, query: &str) -> Result<(Role, String), ConnectionError> {
    let role = match path {
        "/ws/agent" => Role::Agent,
        "/ws/viewer" => Role::Viewer,
        _ => return Err(ConnectionError::BadHandshake),
    };
    let code = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("code="))
        .ok_or(ConnectionError::BadHandshake)?
        .to_string();
    if code.is_empty() || code.len() > 64 {
        return Err(ConnectionError::BadHandshake);
    }
    Ok((role, code))
}

async fn handle(mut stream: TcpStream, hub: Arc<SignalingHub>) -> Result<(), ConnectionError> {
    let mut head = Vec::with_capacity(1024);
    read_request_head(&mut stream, &mut head).await?;
    let (path, query) = parse_request_target(&head);

    // 非 WS 路径：直接返回嵌入的主控静态页，不走 WebSocket 握手。
    if !path.starts_with("/ws/") {
        serve_static(&mut stream, &path).await?;
        return Ok(());
    }

    let (role, code) = parse_endpoint(&path, &query)?;

    // 请求头已提前读出：包成透传流先喂给握手，再续接底层 TCP。
    let head_stream = HeadStream {
        head,
        pos: 0,
        inner: stream,
    };
    let ws = accept_async(head_stream).await?;

    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
    if let Err(e) = hub.register(&code, role, tx.clone()).await {
        let (mut sink, _) = ws.split();
        let body = match e {
            HubError::SlotOccupied => "该配对槽位已被占用",
            _ => "信令房间不可用",
        }
        .to_string();
        let err = SignalingMessage::Error {
            code: SignalErrorCode::RoomFull,
            message: body,
        };
        if let Ok(bytes) = err.to_json() {
            let _ = sink
                .send(Message::Text(String::from_utf8_lossy(&bytes).into_owned()))
                .await;
        }
        let _ = sink.send(Message::Close(None)).await;
        return Err(e.into());
    }

    let (mut sink, mut source) = ws.split();

    loop {
        tokio::select! {
            incoming = source.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        let msg = SignalingMessage::from_json(text.as_bytes())
                            .map_err(|e| ConnectionError::Hub(HubError::InvalidMessage(e.to_string())))?;
                        hub.forward(&code, role, &msg).await?;
                        if matches!(msg, SignalingMessage::Bye { .. }) {
                            break;
                        }
                    }
                    Some(Ok(Message::Close(_))) => break,
                    Some(Ok(Message::Binary(_)))
                    | Some(Ok(Message::Ping(_)))
                    | Some(Ok(Message::Pong(_)))
                    | Some(Ok(Message::Frame(_))) => continue,
                    Some(Err(_)) => break,
                    None => break,
                }
            }
            outgoing = rx.recv() => match outgoing {
                Some(bytes) => {
                    let text = String::from_utf8_lossy(&bytes).into_owned();
                    sink.send(Message::Text(text)).await?;
                }
                None => break,
            },
        }
    }

    hub.leave(&code, role).await;
    let _ = sink.send(Message::Close(None)).await;
    Ok(())
}
