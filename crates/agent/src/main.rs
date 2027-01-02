//! Pulsar 被控端 Agent 入口。
//!
//! 默认启动本机 GUI（egui/eframe）；传 `--headless` 走原命令行模式，
//! 供无界面环境、托盘化或脚本化调用。平台后端通过 trait 隔离，
//! Windows / Linux / macOS 各自实现。

use pulsar_agent::gui;
use pulsar_agent::{AgentConfig, AgentSession, BrokerConnection, EncoderKind, Runtime};
use pulsar_shared::{IdentityFingerprint, PairingCode, Role};
use tracing::Level;

/// 初始化控制台日志；级别由 `PULSAR_LOG` 控制（error/warn/info/debug/trace），默认 info。
fn init_logging() {
    let level = match std::env::var("PULSAR_LOG").unwrap_or_default().as_str() {
        "error" => Level::ERROR,
        "warn" => Level::WARN,
        "debug" => Level::DEBUG,
        "trace" => Level::TRACE,
        _ => Level::INFO,
    };
    tracing_subscriber::fmt()
        .with_max_level(level)
        .with_target(false)
        .init();
}

fn main() {
    init_logging();

    let headless = std::env::args().any(|arg| arg == "--headless");
    if headless {
        let rt = tokio::runtime::Runtime::new().expect("tokio 运行时初始化失败");
        rt.block_on(run_headless());
        return;
    }

    // 默认起 GUI；图形后端不可用时回退无头模式，保证仍可命令行使用。
    if let Err(e) = gui::run() {
        tracing::error!(%e, "GUI 启动失败，回退无头模式");
        let rt = tokio::runtime::Runtime::new().expect("tokio 运行时初始化失败");
        rt.block_on(run_headless());
    }
}

/// 无头命令行会话：沿用环境变量配置，行为与 V0 回环测试一致。
async fn run_headless() {
    let broker_url =
        std::env::var("PULSAR_BROKER_URL").unwrap_or_else(|_| "ws://127.0.0.1:8080".to_string());
    // 留空（未设置或空串）都回退到自动生成，避免空配对码被 Broker 握手拒绝。
    let code = std::env::var("PULSAR_CODE")
        .ok()
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| PairingCode::generate().0);
    let masked = PairingCode(code.clone()).masked();

    let mut config = AgentConfig::default();
    // PULSAR_STUN 覆盖默认 STUN/TURN 列表，逗号分隔；留空表示仅 host 候选。
    if let Ok(stun) = std::env::var("PULSAR_STUN") {
        config.ice_servers = stun
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
    }
    // PULSAR_MOCK=0/false 时关闭模拟源，接入本机真实采集/注入后端；默认开 mock。
    if let Ok(mock) = std::env::var("PULSAR_MOCK") {
        config.mock_source = mock != "0" && mock != "false";
    }
    // PULSAR_ENCODER=auto|hardware|soft 选择编码器策略；未知值回落自动。
    if let Ok(encoder) = std::env::var("PULSAR_ENCODER") {
        config.encoder_kind = encoder.parse().unwrap_or(EncoderKind::Auto);
    }
    let mut runtime = Runtime::new();

    // 启动行打印完整配对码：真机回环测试需要把它填进浏览器主控页；
    // 配对码一次性、短 TTL，后续 TOFU 落地后运行期日志仍按掩码口径。
    tracing::info!(
        broker = %broker_url,
        code = %code,
        masked = %masked,
        ice_servers = config.ice_servers.len(),
        "pulsar-agent 启动；模拟源={}，编码={}，帧率={}fps，ICE 服务器={} 个",
        config.mock_source,
        config.session.codec.label(),
        config.session.fps.as_fps(),
        config.ice_servers.len()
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
