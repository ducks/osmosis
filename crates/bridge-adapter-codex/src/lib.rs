//! Codex registration and bounded executable probe. Execution is intentionally unavailable
//! until native policy and approval integration have been implemented and tested.
pub mod approvals;
pub mod cli_events;
pub mod client;
pub mod policy;
pub mod worker;

use async_trait::async_trait;
use bridge_core::Adapter;
use bridge_protocol::*;
use std::{path::Path, time::Duration};
use tokio::process::Command;

pub struct CodexAdapter {
    service: Service,
}
impl CodexAdapter {
    pub fn new(id: ServiceId, owner: PrincipalId) -> Self {
        let operations = [
            Capability::DiscoverSessions,
            Capability::ReadSession,
            Capability::CreateSession,
            Capability::ResumeSession,
            Capability::SubmitTask,
            Capability::StreamEvents,
            Capability::CancelTask,
            Capability::RetrieveArtifacts,
        ]
        .into_iter()
        .map(|cap| {
            (
                cap,
                Support::Unsupported {
                    reason: "Native authorization and approval integration is not implemented"
                        .into(),
                },
            )
        })
        .collect();
        Self {
            service: Service {
                id,
                owner,
                name: "Codex".into(),
                kind: ServiceKind::Agent,
                capabilities: Capabilities { operations },
            },
        }
    }
}
#[async_trait]
impl Adapter for CodexAdapter {
    fn service(&self) -> Service {
        self.service.clone()
    }
}

/// The path comes from the local operator, not an MCP caller. Success means only
/// that the executable reports a version; it proves nothing about login or sandboxing.
pub async fn probe_version(executable: &Path) -> Result<String, BridgeError> {
    let mut command = Command::new(executable);
    command.arg("--version").kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(5), command.output())
        .await
        .map_err(|_| {
            BridgeError::new(ErrorCode::DeadlineExceeded, "Codex version probe timed out")
        })?
        .map_err(|_| {
            BridgeError::new(
                ErrorCode::AdapterUnavailable,
                "Cannot start Codex executable",
            )
        })?;
    if !output.status.success() {
        return Err(BridgeError::new(
            ErrorCode::AdapterUnavailable,
            "Codex version probe failed",
        ));
    }
    let text = std::str::from_utf8(&output.stdout)
        .map_err(|_| BridgeError::new(ErrorCode::IncompatibleProtocol, "Invalid version output"))?
        .trim();
    if !text.starts_with("codex-cli ") || text.len() > 128 || text.chars().any(char::is_control) {
        return Err(BridgeError::new(
            ErrorCode::IncompatibleProtocol,
            "Unrecognized version output",
        ));
    }
    Ok(text.into())
}
