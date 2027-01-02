//! GUI 与后台会话共享的可见状态。
//!
//! 后台 tokio 任务更新这些字段，eframe 主线程每帧读取渲染；
//! 全部经 `Arc<Mutex<..>>` 共享，锁内只做短字段拷贝，不长时间持有。

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use pulsar_shared::SessionConfig;

use crate::config::EncoderKind;
use crate::runtime::SessionState;

/// 面板最多保留的日志条数，避免长时间运行撑大内存。
const MAX_LOG_LINES: usize = 200;

/// 后台会话快照，供 GUI 每帧展示。
#[derive(Clone, Debug)]
pub struct GuiState {
    /// Broker WebSocket 地址（`ws://host:port`）。
    pub broker_url: String,
    /// 是否在本进程内一键拉起 Broker。
    pub start_broker: bool,
    /// 是否使用模拟采集源（不采真屏，开发自测）。
    pub mock_source: bool,
    /// 后台会话是否在运行。
    pub running: bool,
    /// 进程内 Broker 是否已启动。
    pub broker_started: bool,
    /// 会话状态机。
    pub state: SessionState,
    /// 当前配对码（完整，仅本机界面展示；短 TTL 一次性）。
    pub code: String,
    /// 配对码掩码（日志/截图口径）。
    pub masked: String,
    /// 本机身份指纹（临时桩，TOFU 长期密钥落地后替换）。
    pub fingerprint: String,
    /// 会话媒体参数快照。
    pub session: SessionConfig,
    /// 编码器线程数。
    pub encoder_threads: u32,
    /// 编码器选择策略。
    pub encoder_kind: EncoderKind,
    /// 实际生效的编码器后端名（会话建立后回填）。
    pub backend_label: String,
    /// 采集 / 编码 / 注入计数。
    pub frames_captured: u64,
    pub frames_encoded: u64,
    pub events_injected: u64,
    /// 最近一次错误（无则 `None`）。
    pub last_error: Option<String>,
    /// 尾部日志。
    pub logs: VecDeque<String>,
}

impl Default for GuiState {
    fn default() -> Self {
        Self {
            broker_url: "ws://127.0.0.1:8080".to_string(),
            start_broker: true,
            mock_source: true,
            running: false,
            broker_started: false,
            state: SessionState::Idle,
            code: String::new(),
            masked: String::new(),
            fingerprint: "agent-local".to_string(),
            session: SessionConfig::default(),
            encoder_threads: 1,
            encoder_kind: EncoderKind::default(),
            backend_label: String::new(),
            frames_captured: 0,
            frames_encoded: 0,
            events_injected: 0,
            last_error: None,
            logs: VecDeque::new(),
        }
    }
}

impl GuiState {
    pub fn new() -> Self {
        Self::default()
    }

    /// 追加一条日志，超出容量时丢弃最早的条目。
    pub fn push_log(&mut self, line: impl Into<String>) {
        self.logs.push_back(line.into());
        while self.logs.len() > MAX_LOG_LINES {
            self.logs.pop_front();
        }
    }

    /// 会话结束（手动停止或异常退出）后回到空闲。
    pub fn reset_to_idle(&mut self) {
        self.running = false;
        self.state = SessionState::Idle;
        self.last_error = None;
        self.frames_captured = 0;
        self.frames_encoded = 0;
        self.events_injected = 0;
    }
}

/// 跨线程共享状态句柄。
pub type SharedState = Arc<Mutex<GuiState>>;
