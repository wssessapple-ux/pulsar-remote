//! WebSocket 信令服务：在 TcpListener 上升级 WebSocket，按配对码把报文路由给对端。

use std::net::SocketAddr;
use std::sync::Arc;

use futures_util::{SinkExt, StreamExt};
use pulsar_shared::{Role, SignalErrorCode, SignalingMessage};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::http::{Request, Response};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{accept_hdr_async, WebSocketStream};

use crate::hub::{HubError, SignalingHub};

/// 连接级错误。
#[derive(Debug, thiserror::Error)]
pub enum ConnectionError {
    #[error("信令路由错误：{0}")]
    Hub(#[from] HubError),
    #[error("WebSocket 错误：{0}")]
    Ws(#[from] tokio_tungstenite::tungstenite::Error),
    #[error("路径或配对码非法")]
    BadHandshake,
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

async fn handle(stream: TcpStream, hub: Arc<SignalingHub>) -> Result<(), ConnectionError> {
    let mut path = String::new();
    let mut query = String::new();

    let ws: WebSocketStream<TcpStream> =
        accept_hdr_async(stream, |req: &Request<()>, resp: Response<()>| {
            path = req.uri().path().to_string();
            query = req.uri().query().unwrap_or_default().to_string();
            Ok::<_, tokio_tungstenite::tungstenite::http::Response<Option<String>>>(resp)
        })
        .await?;

    let (role, code) = parse_endpoint(&path, &query)?;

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
