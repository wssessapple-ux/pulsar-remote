//! 后台会话任务：被 GUI（或无头 CLI）复用，拉起可选进程内 Broker 并跑 Agent 会话。

use std::net::SocketAddr;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use pulsar_broker::SignalingHub;
use pulsar_shared::{IdentityFingerprint, PairingCode, Role, SessionConfig};

use crate::config::EncoderKind;
use crate::runtime::SessionState;
use crate::{AgentConfig, AgentSession, BrokerConnection, SharedState};

/// 一次后台会话所需的输入配置。
#[derive(Clone, Debug)]
pub struct RunnerConfig {
    pub broker_url: String,
    pub code: String,
    pub mock_source: bool,
    pub start_broker: bool,
    /// GUI 选定的会话媒体参数（分辨率/帧率/码率）。
    pub session: SessionConfig,
    /// 编码器线程数。
    pub encoder_threads: u32,
    /// 编码器选择策略。
    pub encoder_kind: EncoderKind,
}

/// 把 `ws://host:port` 解析成绑定用 SocketAddr。
fn broker_addr(url: &str) -> Result<SocketAddr, String> {
    let rest = url.trim();
    let rest = rest
        .strip_prefix("wss://")
        .or_else(|| rest.strip_prefix("ws://"))
        .unwrap_or(rest);
    let rest = rest.split('/').next().unwrap_or(rest);
    let (host, port) = match rest.rsplit_once(':') {
        Some((h, p)) => (h.to_string(), p.parse::<u16>().map_err(|e| e.to_string())?),
        None => (rest.to_string(), 8080u16),
    };
    SocketAddr::from_str(&format!("{host}:{port}")).map_err(|e| e.to_string())
}

/// 在后台 tokio 任务里跑完整会话；进度与错误写回共享状态。
pub async fn run_session(shared: SharedState, cfg: RunnerConfig) {
    {
        let mut s = shared.lock().unwrap();
        s.running = true;
        s.state = SessionState::WaitingPairing;
        s.broker_started = false;
        s.last_error = None;
        s.code = cfg.code.clone();
        s.masked = PairingCode(cfg.code.clone()).masked();
        s.push_log(format!(
            "启动被控端：Broker={}，模拟源={}，会话={}×{}@{}fps，码率={}kbps，编码线程={}",
            cfg.broker_url,
            cfg.mock_source,
            cfg.session.width,
            cfg.session.height,
            cfg.session.fps.as_fps(),
            cfg.session.max_bitrate_kbps,
            cfg.encoder_threads
        ));
    }

    // 可选：在本进程内拉起信令 Broker，免去单独启动 broker.exe。
    if cfg.start_broker {
        match broker_addr(&cfg.broker_url) {
            Ok(addr) => {
                let hub = Arc::new(SignalingHub::default());
                tokio::spawn(async move {
                    if let Err(e) = pulsar_broker::server::serve(addr, hub).await {
                        tracing::error!(%e, "进程内 Broker 退出");
                    }
                });
                let mut s = shared.lock().unwrap();
                s.broker_started = true;
                s.push_log(format!("进程内 Broker 已监听 {addr}"));
            }
            Err(e) => {
                let mut s = shared.lock().unwrap();
                s.last_error = Some(format!("解析 Broker 地址失败：{e}"));
                s.push_log(format!("错误：{e}"));
                s.reset_to_idle();
                return;
            }
        }
    }

    let config = AgentConfig {
        mock_source: cfg.mock_source,
        session: cfg.session.clone(),
        encoder_threads: cfg.encoder_threads,
        encoder_kind: cfg.encoder_kind,
        ..Default::default()
    };

    let mut conn = match BrokerConnection::connect(&cfg.broker_url, Role::Agent, &cfg.code).await {
        Ok(conn) => conn,
        Err(e) => {
            let mut s = shared.lock().unwrap();
            s.last_error = Some(e.to_string());
            s.push_log(format!("连接 Broker 失败：{e}"));
            s.reset_to_idle();
            return;
        }
    };

    // TODO: 临时本机指纹；TOFU 长期身份密钥与指纹生成在安全切片落地。
    let fingerprint = IdentityFingerprint::new("agent-local".to_string());
    let mut session = AgentSession::new(config, fingerprint);
    {
        let mut s = shared.lock().unwrap();
        s.backend_label = session.encoder_label().to_string();
    }

    // 会话运行期间，定时把后台任务累积的计数快照写回共享状态，供 GUI 面板刷新。
    let counters = session.counters();
    let shared_refresh = shared.clone();
    let refresher = tokio::spawn(async move {
        let tick = tokio::time::interval(Duration::from_millis(250));
        tokio::pin!(tick);
        loop {
            tick.tick().await;
            let (captured, encoded, injected) = counters.snapshot();
            if let Ok(mut state) = shared_refresh.lock() {
                state.frames_captured = captured;
                state.frames_encoded = encoded;
                state.events_injected = injected;
            }
        }
    });

    let result = session.run(&mut conn).await;
    refresher.abort();
    let _ = conn.close().await;

    match result {
        Ok(()) => {
            let mut s = shared.lock().unwrap();
            s.push_log("会话正常结束");
            s.reset_to_idle();
        }
        Err(e) => {
            let mut s = shared.lock().unwrap();
            s.last_error = Some(e.to_string());
            s.push_log(format!("会话异常退出：{e}"));
            s.reset_to_idle();
        }
    }
}
