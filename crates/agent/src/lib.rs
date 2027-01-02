//! Pulsar 被控端 Agent 库。

pub mod config;
pub mod gui;
pub mod gui_state;
pub mod input_channel;
pub mod mock;
pub mod platform;
pub mod runner;
pub mod runtime;
pub mod session;
pub mod signaling;
pub mod webrtc;

pub use config::{AgentConfig, EncoderKind, ListenAddr};
pub use gui_state::SharedState;
pub use input_channel::InputIngestor;
pub use runtime::{Runtime, SessionState};
pub use session::AgentSession;
pub use signaling::{BrokerConnection, SignalClientError};
