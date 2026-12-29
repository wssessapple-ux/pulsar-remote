//! Pulsar 被控端 Agent 入口。
//!
//! 职责：连接 Broker 信令、配对确认、后续接入采集/编码/输入注入与 WebRTC 会话。
//! 平台后端通过 trait 隔离，Windows / Linux / macOS 各自实现。

use pulsar_agent::{AgentConfig, AgentSession, BrokerConnection, Runtime};
use pulsar_shared::{IdentityFingerprint, PairingCode, Role};

#[tokio::main]
async fn main() {
    let broker_url = std::env::var("PULSAR_BROKER_URL")
        .unwrap_or_else(|_| "ws://127.0.0.1:8080".to_string());
    let code = std::env::var("PULSAR_CODE").unwrap_or_else(|_| PairingCode::generate().0);
    let masked = PairingCode(code.clone()).masked();

    let config = AgentConfig::default();
    let mut runtime = Runtime::new();

    tracing::info!(
        broker = %broker_url,
        code = %masked,
        "pulsar-agent 启动；模拟源={}，编码={}，帧率={}fps",
        config.mock_source,
        config.session.codec.label(),
        config.session.fps.as_fps()
    );

    let mut conn = match BrokerConnection::connect(&broker_url, Role::Agent, &code).await {
        Ok(conn) => conn,
        Err(e) => {
            tracing::error!(%e, "连接 Broker 失败");
            return;
        }
    };
    runtime.mark_waiting();

    // TODO: 临时本机指纹；TOFU 长期身份密钥与指纹生成在安全切片落地。
    let fingerprint = IdentityFingerprint::new("agent-local".to_string());
    let mut session = AgentSession::new(config, fingerprint);

    let result = session.run(&mut conn).await;
    let _ = conn.close().await;
    runtime.emergency_stop();

    if let Err(e) = result {
        tracing::error!(%e, "会话异常退出");
    }
}
