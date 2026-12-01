//! Deterministic adapter fixtures. No model calls or filesystem execution.
use async_trait::async_trait;
use bridge_core::{Actor, Adapter, require_owner};
use bridge_protocol::{requests::*, *};

pub struct DiscoveryAdapter {
    service: Service,
    sessions: Vec<Session>,
}
impl DiscoveryAdapter {
    pub fn new(service: Service, sessions: Vec<Session>) -> Self {
        Self { service, sessions }
    }
}
#[async_trait]
impl Adapter for DiscoveryAdapter {
    fn service(&self) -> Service {
        let mut service = self.service.clone();
        service.capabilities.operations.clear();
        service.capabilities.operations.insert(
            Capability::DiscoverSessions,
            Support::Supported {
                constraints: vec!["Single fixture page".into()],
            },
        );
        service
    }
    async fn list_sessions(
        &self,
        actor: &Actor,
        request: ListSessions,
    ) -> Result<Page<Session>, BridgeError> {
        require_owner(actor, &self.service)?;
        request.page.validate()?;
        if request.agent_id != self.service.id {
            return Err(BridgeError::new(
                ErrorCode::PermissionDenied,
                "Resource is not accessible",
            ));
        }
        if request.page.cursor.is_some() {
            return Err(BridgeError::invalid("Fixture has no continuation cursor"));
        }
        let sessions: Vec<_> = self
            .sessions
            .iter()
            .filter(|s| s.service_id == request.agent_id && s.workspace_id == request.workspace_id)
            .cloned()
            .collect();
        if sessions.len() > request.page.limit as usize {
            return Err(BridgeError::invalid("Fixture exceeds requested page"));
        }
        Ok(Page {
            items: sessions,
            next_cursor: None,
            coverage: "Configured fixture only".into(),
        })
    }
}
/// A non-agent service does not synthesize sessions or execution.
pub struct MessageOnlyService(pub Service);
#[async_trait]
impl Adapter for MessageOnlyService {
    fn service(&self) -> Service {
        let mut service = self.0.clone();
        service.kind = ServiceKind::Service;
        // Mailbox routing is owned by the bridge, not this fixture adapter.
        service.capabilities = Capabilities::default();
        service
    }
}
