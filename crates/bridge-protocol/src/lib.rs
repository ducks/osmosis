//! Service-neutral wire contracts. Native harness IDs never become bridge authority.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

pub mod approvals;
pub mod connection;
pub mod requests;
pub const SCHEMA_VERSION: u32 = 1;
pub const MAX_CONTEXT_BYTES: usize = 256 * 1024;
pub const MAX_MESSAGE_BYTES: usize = 64 * 1024;
pub const MAX_PAGE_SIZE: u32 = 100;
pub const MAX_ARTIFACT_CHUNK: u32 = 256 * 1024;

macro_rules! id {
    ($($name:ident),+) => {$ (
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema)]
        #[serde(transparent)]
        pub struct $name(pub Uuid);
        impl $name { pub fn new() -> Self { Self(Uuid::new_v4()) } }
        impl Default for $name { fn default() -> Self { Self::new() } }
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { self.0.fmt(f) }
        }
    )+};
}
id!(
    ServiceId,
    SessionId,
    TaskId,
    MessageId,
    ArtifactId,
    WorkspaceId,
    PrincipalId,
    CorrelationId,
    BundleId,
    CredentialId,
    ApprovalId
);

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    DiscoverSessions,
    ReadSession,
    CreateSession,
    ResumeSession,
    SubmitTask,
    StreamEvents,
    CancelTask,
    RetrieveArtifacts,
    SendMessage,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum Support {
    Supported { constraints: Vec<String> },
    Unsupported { reason: String },
    Unavailable { reason: String },
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Capabilities {
    pub operations: BTreeMap<Capability, Support>,
}
impl Capabilities {
    pub fn require(&self, capability: Capability) -> Result<(), BridgeError> {
        match self.operations.get(&capability) {
            Some(Support::Supported { .. }) => Ok(()),
            Some(Support::Unavailable { .. }) => Err(BridgeError::new(
                ErrorCode::AdapterUnavailable,
                "Adapter capability is unavailable",
            )),
            _ => Err(BridgeError::unsupported()),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ServiceKind {
    Agent,
    Service,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Service {
    pub id: ServiceId,
    pub owner: PrincipalId,
    pub name: String,
    pub kind: ServiceKind,
    pub capabilities: Capabilities,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Session {
    pub id: SessionId,
    pub service_id: ServiceId,
    pub workspace_id: WorkspaceId,
    pub active_task: Option<TaskId>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContextBundle {
    pub schema_version: u32,
    pub id: BundleId,
    pub parent: Option<BundleId>,
    pub title: String,
    /// Explicit user-authorized task, separate from reference material.
    pub objective: String,
    pub reference_material: Vec<String>,
    pub constraints: Vec<String>,
    pub decisions: Vec<String>,
    pub open_questions: Vec<String>,
    pub acceptance_criteria: Vec<String>,
    pub provenance: Vec<String>,
    pub artifacts: Vec<ArtifactId>,
}
impl ContextBundle {
    pub fn validate(&self) -> Result<(), BridgeError> {
        if self.schema_version != SCHEMA_VERSION {
            return Err(BridgeError::invalid("Unsupported context schema version"));
        }
        if self.title.trim().is_empty() || self.objective.trim().is_empty() {
            return Err(BridgeError::invalid(
                "Context requires a title and objective",
            ));
        }
        validate_size(self, MAX_CONTEXT_BYTES)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Queued,
    Dispatching,
    Running,
    WaitingForApproval,
    Reconciling,
    Succeeded,
    Failed,
    Cancelled,
    TimedOut,
    OutcomeUnknown,
}
impl TaskState {
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Succeeded | Self::Failed | Self::Cancelled | Self::TimedOut
        )
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TaskReceipt {
    pub task_id: TaskId,
    pub session_id: SessionId,
    pub state: TaskState,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TaskStatus {
    pub receipt: TaskReceipt,
    pub error: Option<BridgeError>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum TaskResult {
    Pending {
        receipt: TaskReceipt,
    },
    Complete {
        receipt: TaskReceipt,
        summary: String,
        artifacts: Vec<ArtifactId>,
        changes: Vec<String>,
        changes_complete: bool,
    },
    Error {
        receipt: TaskReceipt,
        error: BridgeError,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MessageBody {
    pub text: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "type",
    content = "payload",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum MessagePayload {
    Task(Box<ContextBundle>),
    Result(MessageBody),
    Question(MessageBody),
    Decision(MessageBody),
    Review(MessageBody),
    Error(BridgeError),
    Status(MessageBody),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryStatus {
    Stored,
    Available,
    Expired,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Message {
    pub workspace_id: WorkspaceId,
    pub schema_version: u32,
    pub id: MessageId,
    pub correlation_id: CorrelationId,
    pub sender: PrincipalId,
    /// Present only when ingress authenticated a service-bound credential.
    #[serde(default)]
    pub sender_service: Option<ServiceId>,
    pub recipient: ServiceId,
    pub session_id: Option<SessionId>,
    pub task_id: Option<TaskId>,
    pub parent_message_id: Option<MessageId>,
    /// UTC Unix milliseconds, assigned by the bridge.
    pub timestamp_ms: u64,
    pub body: MessagePayload,
    pub artifacts: Vec<ArtifactId>,
    pub delivery_status: DeliveryStatus,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    pub id: ArtifactId,
    pub task_id: TaskId,
    pub name: String,
    pub media_type: String,
    pub size: u64,
    pub sha256: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArtifactChunk {
    pub artifact: Artifact,
    pub offset: u64,
    pub base64: String,
    pub next_offset: Option<u64>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub next_cursor: Option<String>,
    pub coverage: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CancelReceipt {
    pub task_id: TaskId,
    pub cancellation_requested: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    InvalidRequest,
    UnsupportedOperation,
    Unauthenticated,
    PermissionDenied,
    NotFound,
    SessionBusy,
    ApprovalRequired,
    AdapterUnavailable,
    IncompatibleProtocol,
    DeadlineExceeded,
    IdempotencyConflict,
    QueueFull,
    InvalidTransition,
    StaleDispatch,
    Cancelled,
    OutcomeUnknown,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, thiserror::Error)]
#[error("{code:?}: {message}")]
#[serde(deny_unknown_fields)]
pub struct BridgeError {
    pub code: ErrorCode,
    pub message: String,
}
impl BridgeError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
    pub fn unsupported() -> Self {
        Self::new(
            ErrorCode::UnsupportedOperation,
            "Operation is not supported",
        )
    }
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidRequest, message)
    }
}
pub fn validate_size(value: &impl Serialize, max: usize) -> Result<(), BridgeError> {
    let bytes =
        serde_json::to_vec(value).map_err(|_| BridgeError::invalid("Cannot encode input"))?;
    if bytes.len() > max {
        return Err(BridgeError::invalid("Input exceeds size limit"));
    }
    Ok(())
}

/// One-time choices only: no persistent or session-wide permission grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    AcceptOnce,
    Decline,
    Cancel,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalKind {
    Command,
    FileChange,
    HumanCheckpoint,
}
