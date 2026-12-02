//! Harness-independent adapter boundary. This crate never launches a process.
pub mod task;
pub mod workspace;

use async_trait::async_trait;
use bridge_protocol::{requests::*, *};
use tokio::sync::mpsc;

/// Constructed by a trusted ingress, never deserialized from tool input.
#[derive(Debug, Clone)]
pub struct Actor {
    pub principal: PrincipalId,
}
#[derive(Debug, Clone)]
pub enum ExecutionEvent {
    Progress { task_id: TaskId, text: String },
    ApprovalRequired { task_id: TaskId, request_id: String },
    Finished(TaskResult),
}
pub type EventStream = mpsc::Receiver<Result<ExecutionEvent, BridgeError>>;

/// Each implementation must report what it actually supports. Defaults fail closed.
#[async_trait]
pub trait Adapter: Send + Sync {
    fn service(&self) -> Service;
    async fn list_sessions(
        &self,
        _actor: &Actor,
        _request: ListSessions,
    ) -> Result<Page<Session>, BridgeError> {
        Err(BridgeError::unsupported())
    }
    async fn get_session(
        &self,
        _actor: &Actor,
        _request: GetSession,
    ) -> Result<Session, BridgeError> {
        Err(BridgeError::unsupported())
    }
    async fn create_session(
        &self,
        _actor: &Actor,
        _request: CreateSession,
    ) -> Result<Session, BridgeError> {
        Err(BridgeError::unsupported())
    }
    async fn submit(
        &self,
        _actor: &Actor,
        _task: TaskId,
        _request: DelegateTask,
    ) -> Result<(), BridgeError> {
        Err(BridgeError::unsupported())
    }
    async fn resume(
        &self,
        _actor: &Actor,
        _task: TaskId,
        _request: ResumeSession,
    ) -> Result<(), BridgeError> {
        Err(BridgeError::unsupported())
    }
    async fn events(&self, _actor: &Actor, _task: TaskId) -> Result<EventStream, BridgeError> {
        Err(BridgeError::unsupported())
    }
    async fn cancel(
        &self,
        _actor: &Actor,
        _request: CancelTask,
    ) -> Result<CancelReceipt, BridgeError> {
        Err(BridgeError::unsupported())
    }
    async fn artifact(
        &self,
        _actor: &Actor,
        _request: GetArtifact,
    ) -> Result<ArtifactChunk, BridgeError> {
        Err(BridgeError::unsupported())
    }
}

/// Authorization helpers are separate from capabilities: support does not grant access.
pub fn require_owner(actor: &Actor, service: &Service) -> Result<(), BridgeError> {
    if actor.principal != service.owner {
        return Err(BridgeError::new(
            ErrorCode::PermissionDenied,
            "Resource is not accessible",
        ));
    }
    Ok(())
}
