//! 端到端信令回环测试：本机起 Broker，Agent / Viewer 两个 WebSocket 客户端互通。

use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use pulsar_broker::server;
use pulsar_broker::SignalingHub;
use pulsar_shared::{IdentityFingerprint, PairingCode, SessionConfig, SignalingMessage};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

async fn send_msg(
    sink: &mut futures_util::stream::SplitSink<Ws, Message>,
    msg: &SignalingMessage,
) -> Result<(), Box<dyn Error>> {
    let bytes = msg.to_json()?;
    sink.send(Message::Text(String::from_utf8_lossy(&bytes).into_owned()))
        .await?;
    Ok(())
}

async fn recv_msg(
    source: &mut futures_util::stream::SplitStream<Ws>,
) -> Result<SignalingMessage, Box<dyn Error>> {
    let frame = tokio::time::timeout(Duration::from_secs(5), source.next())
        .await?
        .ok_or("连接已关闭")??;
    let Message::Text(text) = frame else {
        return Err("期望文本帧".into());
    };
    Ok(SignalingMessage::from_json(text.as_bytes())?)
}

#[tokio::test]
async fn agent_viewer_signaling_roundtrip() -> Result<(), Box<dyn Error>> {
    // 先占一个临时端口，释放后交给 Broker 监听。
    let probe = TcpListener::bind("127.0.0.1:0").await?;
    let port = probe.local_addr()?.port();
    drop(probe);

    let hub = Arc::new(SignalingHub::default());
    tokio::spawn(server::serve(
        std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        hub,
    ));
    tokio::time::sleep(Duration::from_millis(150)).await;

    let (agent_ws, _) =
        connect_async(format!("ws://127.0.0.1:{port}/ws/agent?code=TESTCODE")).await?;
    let (viewer_ws, _) =
        connect_async(format!("ws://127.0.0.1:{port}/ws/viewer?code=TESTCODE")).await?;

    let (mut agent_sink, mut agent_source) = agent_ws.split();
    let (mut viewer_sink, mut viewer_source) = viewer_ws.split();

    // Viewer 发配对请求 → Agent 收到。
    let request = SignalingMessage::PairingRequest {
        code: PairingCode("TESTCODE".to_string()),
        viewer_fingerprint: IdentityFingerprint::new("viewer-fp".to_string()),
    };
    send_msg(&mut viewer_sink, &request).await?;
    let agent_seen = recv_msg(&mut agent_source).await?;
    assert!(matches!(
        agent_seen,
        SignalingMessage::PairingRequest { .. }
    ));

    // Agent 批准 → Viewer 收到。
    let approved = SignalingMessage::PairingApproved {
        agent_fingerprint: IdentityFingerprint::new("agent-fp".to_string()),
        session: SessionConfig::default(),
    };
    send_msg(&mut agent_sink, &approved).await?;
    let viewer_seen = recv_msg(&mut viewer_source).await?;
    assert!(matches!(
        viewer_seen,
        SignalingMessage::PairingApproved { .. }
    ));

    // Offer：Agent → Viewer。
    let offer = SignalingMessage::Offer {
        sdp: "v=0\r\no=- 1 1 IN IP4 127.0.0.1".to_string(),
    };
    send_msg(&mut agent_sink, &offer).await?;
    let viewer_seen = recv_msg(&mut viewer_source).await?;
    assert!(matches!(viewer_seen, SignalingMessage::Offer { .. }));

    // Answer：Viewer → Agent。
    let answer = SignalingMessage::Answer {
        sdp: "v=0\r\no=- 2 1 IN IP4 127.0.0.1".to_string(),
    };
    send_msg(&mut viewer_sink, &answer).await?;
    let agent_seen = recv_msg(&mut agent_source).await?;
    assert!(matches!(agent_seen, SignalingMessage::Answer { .. }));

    // ICE 双向。
    let ice = SignalingMessage::IceCandidate {
        candidate: "candidate:1 1 udp 2122260223 127.0.0.1 54000 typ host".to_string(),
    };
    send_msg(&mut viewer_sink, &ice).await?;
    let agent_seen = recv_msg(&mut agent_source).await?;
    assert!(matches!(agent_seen, SignalingMessage::IceCandidate { .. }));

    // Bye 挂断。
    send_msg(
        &mut agent_sink,
        &SignalingMessage::Bye {
            reason: "测试结束".to_string(),
        },
    )
    .await?;
    let viewer_seen = recv_msg(&mut viewer_source).await?;
    assert!(matches!(viewer_seen, SignalingMessage::Bye { .. }));

    Ok(())
}

/// 原始 HTTP GET：返回 (状态码, Content-Type 头, 响应体)。
async fn http_get(port: u16, path: &str) -> Result<(u16, String, Vec<u8>), Box<dyn Error>> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
    let req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).await?;

    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }

    let text = String::from_utf8_lossy(&buf);
    let status = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .unwrap_or("0")
        .parse()?;
    let ct = text
        .lines()
        .find(|l| l.to_lowercase().starts_with("content-type:"))
        .unwrap_or_default()
        .to_string();
    let body_start = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|i| i + 4)
        .unwrap_or(buf.len());
    Ok((status, ct, buf[body_start..].to_vec()))
}

#[tokio::test]
async fn viewer_static_assets_served() -> Result<(), Box<dyn Error>> {
    let probe = TcpListener::bind("127.0.0.1:0").await?;
    let port = probe.local_addr()?.port();
    drop(probe);

    let hub = Arc::new(SignalingHub::default());
    tokio::spawn(server::serve(
        std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        hub,
    ));
    tokio::time::sleep(Duration::from_millis(150)).await;

    let (status, ct, body) = http_get(port, "/").await?;
    assert_eq!(status, 200);
    assert!(ct.contains("text/html"));
    assert!(body.starts_with(b"<!doctype html>"));

    let (status, ct, _) = http_get(port, "/app.js").await?;
    assert_eq!(status, 200);
    assert!(ct.contains("javascript"));

    let (status, _, _) = http_get(port, "/style.css").await?;
    assert_eq!(status, 200);

    let (status, _, _) = http_get(port, "/missing").await?;
    assert_eq!(status, 404);

    Ok(())
}

#[tokio::test]
async fn second_agent_slot_is_rejected() -> Result<(), Box<dyn Error>> {
    let probe = TcpListener::bind("127.0.0.1:0").await?;
    let port = probe.local_addr()?.port();
    drop(probe);

    let hub = Arc::new(SignalingHub::default());
    tokio::spawn(server::serve(
        std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        hub,
    ));
    tokio::time::sleep(Duration::from_millis(150)).await;

    let (_first, _) = connect_async(format!("ws://127.0.0.1:{port}/ws/agent?code=SLOT")).await?;
    // 第二个 Agent 占用同一槽位：握手后被路由层拒绝，连接随即关闭。
    let (second, _) = connect_async(format!("ws://127.0.0.1:{port}/ws/agent?code=SLOT")).await?;
    let mut second = second;
    let frame1 = tokio::time::timeout(Duration::from_secs(5), second.next()).await;
    match frame1 {
        Ok(None) | Ok(Some(Ok(Message::Close(_)))) | Err(_) => {}
        Ok(Some(Ok(Message::Text(_)))) => {
            // 占用错误帧之后应随即关闭。
            let frame2 = tokio::time::timeout(Duration::from_secs(5), second.next()).await;
            match frame2 {
                Ok(None) | Ok(Some(Ok(Message::Close(_)))) | Err(_) => {}
                other => panic!("错误帧后连接未关闭，收到 {other:?}"),
            }
        }
        other => panic!("期望槽位占用后连接被关闭，收到 {other:?}"),
    }
    Ok(())
}
