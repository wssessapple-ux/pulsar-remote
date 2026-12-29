//! Agent 信令客户端回环测试：进程内起 Broker，Agent 接入后回应 Viewer 配对请求。

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use pulsar_agent::{AgentConfig, AgentSession, BrokerConnection};
use pulsar_broker::{server, SignalingHub};
use pulsar_shared::{IdentityFingerprint, PairingCode, Role, SignalingMessage};
use tokio::net::TcpListener;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;

#[tokio::test]
async fn agent_session_approves_viewer() {
    let probe = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);

    let hub = Arc::new(SignalingHub::default());
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    tokio::spawn(server::serve(addr, hub));
    tokio::time::sleep(Duration::from_millis(150)).await;

    let code = "TESTCODE";
    let base = format!("ws://127.0.0.1:{port}");

    let mut agent_conn = BrokerConnection::connect(&base, Role::Agent, code)
        .await
        .unwrap();
    let config = AgentConfig {
        webrtc: false,
        ..AgentConfig::default()
    };
    let mut session = AgentSession::new(config, IdentityFingerprint::new("agent-fp".to_string()));
    let task = tokio::spawn(async move { session.run(&mut agent_conn).await });

    let (viewer, _) = connect_async(format!("{base}/ws/viewer?code={code}"))
        .await
        .unwrap();
    let (mut vsink, mut vsource) = viewer.split();

    let request = SignalingMessage::PairingRequest {
        code: PairingCode(code.to_string()),
        viewer_fingerprint: IdentityFingerprint::new("viewer-fp".to_string()),
    };
    let bytes = request.to_json().unwrap();
    vsink
        .send(Message::Text(String::from_utf8_lossy(&bytes).into_owned()))
        .await
        .unwrap();

    let frame = tokio::time::timeout(Duration::from_secs(5), vsource.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let Message::Text(text) = frame else {
        panic!("期望文本帧，收到非文本帧");
    };
    let msg = SignalingMessage::from_json(text.as_bytes()).unwrap();
    assert!(matches!(msg, SignalingMessage::PairingApproved { .. }));

    task.abort();
}
