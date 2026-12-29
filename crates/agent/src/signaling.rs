//! 被控端到 Broker 的 WebSocket 信令客户端。
//!
//! 只负责把 [`SignalingMessage`] 序列化进 WebSocket 文本帧、再把对端文本帧
//! 反序列化回来；配对流程与媒体协商由上层会话编排驱动。

use futures_util::{SinkExt, StreamExt};
use pulsar_shared::{websocket_url, Role, SignalingMessage};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

/// 本端 WebSocket 流类型（纯 ws，不走 TLS）。
pub type AgentWs = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// 信令客户端错误。
#[derive(Debug, thiserror::Error)]
pub enum SignalClientError {
    #[error("WebSocket 连接失败：{0}")]
    Connect(String),
    #[error("信令帧收发失败：{0}")]
    Io(String),
    #[error("报文编解码失败：{0}")]
    Protocol(String),
}

/// 与 Broker 的一条信令连接，已拆成读写两个通道。
pub struct BrokerConnection {
    sink: futures_util::stream::SplitSink<AgentWs, Message>,
    source: futures_util::stream::SplitStream<AgentWs>,
}

impl BrokerConnection {
    /// 连接 Broker 并以指定角色占用配对码槽位。
    ///
    /// `base` 形如 `ws://127.0.0.1:8080`；`code` 为一次性配对码。
    pub async fn connect(base: &str, role: Role, code: &str) -> Result<Self, SignalClientError> {
        let url = websocket_url(base, role, code);
        let (ws, _) = connect_async(url)
            .await
            .map_err(|e| SignalClientError::Connect(e.to_string()))?;
        let (sink, source) = ws.split();
        Ok(Self { sink, source })
    }

    /// 发送一条信令报文。
    pub async fn send(&mut self, msg: &SignalingMessage) -> Result<(), SignalClientError> {
        let bytes = msg
            .to_json()
            .map_err(|e| SignalClientError::Protocol(e.to_string()))?;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        self.sink
            .send(Message::Text(text))
            .await
            .map_err(|e| SignalClientError::Io(e.to_string()))?;
        Ok(())
    }

    /// 等待对端下一条信令报文；连接关闭返回 `Ok(None)`。
    ///
    /// 自动吞掉 Ping/Pong/Binary/裸 Frame 等链路控制帧，只向上交付文本报文。
    pub async fn recv(&mut self) -> Result<Option<SignalingMessage>, SignalClientError> {
        loop {
            let frame = self
                .source
                .next()
                .await
                .ok_or_else(|| SignalClientError::Io("连接已关闭".to_string()))?;
            let frame = frame.map_err(|e| SignalClientError::Io(e.to_string()))?;
            match frame {
                Message::Text(text) => {
                    let msg = SignalingMessage::from_json(text.as_bytes())
                        .map_err(|e| SignalClientError::Protocol(e.to_string()))?;
                    return Ok(Some(msg));
                }
                Message::Close(_) => return Ok(None),
                Message::Binary(_) | Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {
                    continue
                }
            }
        }
    }

    /// 主动发关闭帧并断开连接。
    pub async fn close(&mut self) -> Result<(), SignalClientError> {
        self.sink
            .send(Message::Close(None))
            .await
            .map_err(|e| SignalClientError::Io(e.to_string()))?;
        Ok(())
    }
}
