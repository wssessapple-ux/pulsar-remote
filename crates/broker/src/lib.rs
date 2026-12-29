//! Pulsar Broker：配对码临时映射、信令路由、候选交换；Broker 只路由信令，不保存账号、不接触媒体明文。

pub mod hub;
pub mod server;

use std::collections::HashMap;
use std::time::{Duration, Instant};

pub use hub::{HubError, SignalingHub};

use pulsar_shared::{IdentityFingerprint, PairingCode, PulsarError, SessionConfig};

/// 单个配对会话的登记信息。
#[derive(Clone, Debug)]
pub struct PairingEntry {
    pub viewer_fingerprint: IdentityFingerprint,
    pub agent_fingerprint: Option<IdentityFingerprint>,
    pub session: Option<SessionConfig>,
    pub created_at: Instant,
    pub ttl: Duration,
}

impl PairingEntry {
    pub fn is_expired(&self, now: Instant) -> bool {
        now.duration_since(self.created_at) >= self.ttl
    }
}

/// 配对码临时注册表。
#[derive(Debug)]
pub struct PairingRegistry {
    entries: HashMap<String, PairingEntry>,
    ttl: Duration,
}

impl Default for PairingRegistry {
    fn default() -> Self {
        Self::new(Duration::from_secs(120))
    }
}

impl PairingRegistry {
    pub fn new(ttl: Duration) -> Self {
        Self {
            entries: HashMap::new(),
            ttl,
        }
    }

    /// Viewer 凭配对码登记接入请求。
    pub fn register(
        &mut self,
        code: &PairingCode,
        viewer_fingerprint: IdentityFingerprint,
    ) -> Result<(), PulsarError> {
        self.purge_expired();
        if self.entries.contains_key(&code.0) {
            return Err(PulsarError::PairingNotFound);
        }
        self.entries.insert(
            code.0.clone(),
            PairingEntry {
                viewer_fingerprint,
                agent_fingerprint: None,
                session: None,
                created_at: Instant::now(),
                ttl: self.ttl,
            },
        );
        Ok(())
    }

    /// Agent 本地确认后批准接入，返回 Viewer 指纹。
    pub fn approve(
        &mut self,
        code: &PairingCode,
        agent_fingerprint: IdentityFingerprint,
        session: SessionConfig,
    ) -> Result<IdentityFingerprint, PulsarError> {
        self.purge_expired();
        let entry = self
            .entries
            .get_mut(&code.0)
            .ok_or(PulsarError::PairingNotFound)?;
        entry.agent_fingerprint = Some(agent_fingerprint);
        entry.session = Some(session);
        Ok(entry.viewer_fingerprint.clone())
    }

    /// 查询会话登记（不修改状态）。
    pub fn resolve(&self, code: &PairingCode) -> Result<&PairingEntry, PulsarError> {
        let now = Instant::now();
        self.entries
            .get(&code.0)
            .filter(|e| !e.is_expired(now))
            .ok_or(PulsarError::PairingNotFound)
    }

    /// 主动撤销配对码。
    pub fn revoke(&mut self, code: &PairingCode) {
        self.entries.remove(&code.0);
    }

    /// 清理所有过期登记。
    pub fn purge_expired(&mut self) {
        let now = Instant::now();
        self.entries.retain(|_, entry| !entry.is_expired(now));
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pulsar_shared::FrameRate;

    fn viewer() -> IdentityFingerprint {
        IdentityFingerprint::new("viewer-fp".to_string())
    }

    fn agent() -> IdentityFingerprint {
        IdentityFingerprint::new("agent-fp".to_string())
    }

    #[test]
    fn register_then_approve_returns_viewer_fp() {
        let mut registry = PairingRegistry::default();
        let code = PairingCode::generate();
        registry.register(&code, viewer()).unwrap();
        let session = SessionConfig::default();
        let fp = registry.approve(&code, agent(), session).unwrap();
        assert_eq!(fp.as_str(), "viewer-fp");
        let entry = registry.resolve(&code).unwrap();
        assert!(entry.agent_fingerprint.is_some());
        assert!(entry.session.is_some());
    }

    #[test]
    fn unknown_code_is_rejected() {
        let mut registry = PairingRegistry::default();
        let code = PairingCode::generate();
        assert!(registry.resolve(&code).is_err());
        assert!(registry
            .approve(&code, agent(), SessionConfig::default())
            .is_err());
    }

    #[test]
    fn expired_entry_is_purged() {
        let mut registry = PairingRegistry::new(Duration::from_millis(10));
        let code = PairingCode::generate();
        registry.register(&code, viewer()).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        registry.purge_expired();
        assert!(registry.is_empty());
        assert!(registry.resolve(&code).is_err());
    }

    #[test]
    fn revoke_removes_entry() {
        let mut registry = PairingRegistry::default();
        let code = PairingCode::generate();
        registry.register(&code, viewer()).unwrap();
        registry.revoke(&code);
        assert!(registry.is_empty());
    }

    #[test]
    fn default_session_codec_is_h264() {
        assert_eq!(
            SessionConfig::default().codec,
            pulsar_shared::VideoCodec::H264
        );
        assert_eq!(FrameRate::default().as_fps(), 60);
    }
}
