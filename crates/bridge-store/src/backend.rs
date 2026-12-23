//! Backend-neutral persistence boundary. Implementations must preserve the
//! authorization, atomicity, fencing and idempotency contracts of each operation.
use crate::{SqliteStore, StoreError};
use crate::{
    approvals::*, credentials::*, events::*, messages::*, project_updates::*,
    runtime::RuntimeGuard, setup::*, tasks::*,
};
use bridge_core::workspace::{Permission, WorkspaceRoot};
use bridge_protocol::{approvals::*, requests::*, *};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};
type Result<T, E = StoreError> = std::result::Result<T, E>;

/// Connection configuration is owned by the trusted local operator, never agents.
/// Additional backends will add their own typed configuration variants.
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "backend", rename_all = "snake_case", deny_unknown_fields)]
pub enum StorageConfig {
    Sqlite { path: PathBuf },
}

/// Callers depend on this handle, not SQL connections or transaction types.
pub struct Store {
    backend: Box<dyn StorageBackend>,
    capabilities: BTreeSet<StorageOperation>,
}
impl Store {
    pub fn from_backend(backend: impl StorageBackend + 'static) -> Self {
        Self {
            capabilities: backend.capabilities(),
            backend: Box::new(backend),
        }
    }
    /// Backwards-compatible SQLite default; existing paths and permissions persist.
    pub async fn open(path: &Path) -> Result<Self> {
        Self::open_config(&StorageConfig::Sqlite {
            path: path.to_owned(),
        })
        .await
    }
    pub async fn open_config(config: &StorageConfig) -> Result<Self> {
        match config {
            StorageConfig::Sqlite { path } => {
                Ok(Self::from_backend(SqliteStore::open(path).await?))
            }
        }
    }
    pub fn backend_name(&self) -> &'static str {
        self.backend.name()
    }
    pub fn capabilities(&self) -> BTreeSet<StorageOperation> {
        self.capabilities.clone()
    }
    /// Implementation support only; this does not authorize a caller.
    pub fn supports(&self, operation: StorageOperation) -> bool {
        self.capabilities.contains(&operation)
    }
    pub async fn close(self) {
        self.backend.close().await;
    }
    pub fn lock_runtime(&self) -> Result<RuntimeGuard> {
        self.require(StorageOperation::LockRuntime)?;
        self.backend.lock_runtime()
    }
    fn require(&self, operation: StorageOperation) -> Result<()> {
        if self.supports(operation) {
            Ok(())
        } else {
            Err(BridgeError::unsupported().into())
        }
    }
}

// One typed operation catalog generates the trait, capability identifiers and
// dispatch. This keeps all callers on the boundary without triplicating signatures.
macro_rules! storage_operations {
    ($( $(#[$doc:meta])* $variant:ident => $name:ident ( $( $arg:ident : $ty:ty ),* ) -> $ret:ty; )*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum StorageOperation { LockRuntime, $( $variant, )* }

        impl Store {
            pub fn backend_capabilities(name: &str) -> Result<BTreeSet<StorageOperation>> {
                if name != "sqlite" { return Err(BridgeError::unsupported().into()); }
                let mut result = BTreeSet::from([$(StorageOperation::$variant,)*]);
                if cfg!(target_os = "linux") { result.insert(StorageOperation::LockRuntime); }
                else {
                    result.remove(&StorageOperation::CaptureArtifact);
                    result.remove(&StorageOperation::CaptureCompletedArtifact);
                }
                Ok(result)
            }
        }
        #[async_trait::async_trait]
        pub trait StorageBackend: Send + Sync {
            fn name(&self) -> &'static str;
            /// Advertise only operations with their full documented guarantees.
            fn capabilities(&self) -> BTreeSet<StorageOperation>;
            async fn close(&self) {}
            fn lock_runtime(&self) -> Result<RuntimeGuard> { Err(BridgeError::unsupported().into()) }
            $( $(#[$doc])* async fn $name(&self, $( $arg : $ty ),*) -> $ret {
                $( let _ = $arg; )*
                Err(BridgeError::unsupported().into())
            } )*
        }
        #[async_trait::async_trait]
        impl StorageBackend for SqliteStore {
            fn name(&self) -> &'static str { "sqlite" }
            fn capabilities(&self) -> BTreeSet<StorageOperation> {
                Store::backend_capabilities("sqlite").expect("built-in SQLite capabilities")
            }
            async fn close(&self) { SqliteStore::close(self).await; }
            fn lock_runtime(&self) -> Result<RuntimeGuard> { SqliteStore::lock_runtime(self) }
            $( async fn $name(&self, $( $arg : $ty ),*) -> $ret {
                SqliteStore::$name(self, $( $arg ),*).await
            } )*
        }
        impl Store {
            $( $(#[$doc])* pub async fn $name(&self, $( $arg : $ty ),*) -> $ret {
                self.require(StorageOperation::$variant)?;
                self.backend.$name($( $arg ),*).await
            } )*
        }
    }
}
storage_operations! {
    /// Local operator routing only; no grants are created or restored.
    ConfigureProjectSubscription => configure_project_subscription(owner: PrincipalId, subscription: &ProjectSubscription, now: i64) -> Result<bool>;
    DisableProjectSubscription => disable_project_subscription(owner: PrincipalId, id: &str, now: i64) -> Result<bool>;
    ProjectUpdates => project_updates(owner: PrincipalId, id: &str, after: i64, limit: u32) -> Result<ProjectUpdatePage>;
    /// Atomically publish one due update and record its receipt. Never executes tasks.
    PublishProjectUpdate => publish_project_update(owner: PrincipalId, workspace: WorkspaceId, source: ServiceId, now: i64, limits: MailboxLimits) -> Result<Option<ProjectUpdate>>;

    Register => register(principal: PrincipalId, service: &Service) -> Result<(), StoreError>;
    Service => service(principal: PrincipalId, id: ServiceId) -> Result<Option<Service>, StoreError>;
    MapSession => map_session(principal: PrincipalId, session: &Session, native_id: &str) -> Result<(), StoreError>;
    NativeSession => native_session(principal: PrincipalId, id: SessionId) -> Result<Option<String>, StoreError>;
    /// Register an explicit root chosen by the trusted local operator. Registration
    /// grants no access. Root replacements need a new workspace, never silent rebinding.
    ConfigureWorkspace => configure_workspace(owner: PrincipalId, id: WorkspaceId, root: &WorkspaceRoot, now: i64) -> Result<()>;
    SetWorkspaceGrant => set_workspace_grant(owner: PrincipalId, workspace: WorkspaceId, service: ServiceId, permission: Permission, enabled: bool, now: i64) -> Result<()>;
    CheckWorkspaceGrant => check_workspace_grant(owner: PrincipalId, service: ServiceId, workspace: WorkspaceId, permission: Permission) -> Result<()>;
    /// Explicitly add a new destination with read/message grants to an existing workspace.
    AddMailboxRecipient => add_mailbox_recipient(owner: PrincipalId, workspace: WorkspaceId, service: &MailboxService, now: i64) -> Result<()>;
    /// All IDs and roots must be new. Repeating setup cannot restore revoked grants
    /// or replace an existing service/root. Any conflict rolls back the whole set.
    InitializeMailboxes => initialize_mailboxes(setup: &MailboxSetup, root: &WorkspaceRoot, now: i64) -> Result<(), StoreError>;
    /// Explicit local operator provisioning. Does not authorize remote delegation.
    InitializeLocalAgentInWorkspace => initialize_local_agent_in_workspace(setup: &MailboxSetup, root: &WorkspaceRoot, now: i64) -> Result<(), StoreError>;
    InitializeLocalAgent => initialize_local_agent(setup: &MailboxSetup, root: &WorkspaceRoot, now: i64) -> Result<(), StoreError>;
    /// Trusted operator only; never expose issuance or revocation to agents.
    IssueMailboxCredential => issue_mailbox_credential(scope: &CredentialScope, now: i64) -> Result<IssuedCredential>;
    RevokeMailboxCredential => revoke_mailbox_credential(owner: PrincipalId, id: CredentialId, now: i64) -> Result<()>;
    /// Metadata only, with current revocation, expiry and source grants checked.
    /// Call-time operations repeat authentication inside their own transaction.
    MailboxCredentialScope => mailbox_credential_scope(token: &str, now: i64) -> Result<CredentialScope>;
    /// Owner-only ingress for now. A future service credential must be bound to
    /// this principal by authentication, never by a sender field in the payload.
    SendMessage => send_message(owner: PrincipalId, request: &SendMessage, now: i64) -> Result<Message>;
    /// All writers must use the same operator-configured quota. Lowering it does
    /// not evict existing messages or break idempotent retries.
    SendMessageWithLimits => send_message_with_limits(owner: PrincipalId, request: &SendMessage, now: i64, limits: MailboxLimits) -> Result<Message>;
    SendMessageWithCredential => send_message_with_credential(token: &str, request: &SendMessage, now: i64, limits: MailboxLimits) -> Result<Message>;
    /// Non-consuming reads. Available means retrievable, never delivered to or
    /// acknowledged by a running ChatGPT conversation. Grants renew on each read.
    ReadMessages => read_messages(owner: PrincipalId, request: &ReadMessages) -> Result<Page<Message>>;
    ReadMessagesWithCredential => read_messages_with_credential(token: &str, request: &ReadMessages, now: i64) -> Result<Page<Message>>;
    /// Commit a receipt before any native side effect. The caller must already have
    /// authorized execution and artifact/context access. Replays return current state.
    EnqueueAuthorized => enqueue_authorized(owner: PrincipalId, submission: &TaskSubmission, now: i64, limits: TaskLimits) -> Result<TaskReceipt>;
    /// Return only an existing authorized retry; never create a new task/session.
    ReplaySubmission => replay_submission(owner: PrincipalId, submission: &TaskSubmission, now: i64) -> Result<TaskReceipt>;
    Task => task(owner: PrincipalId, id: TaskId) -> Result<Option<TaskRecord>>;
    /// Local runtime only. Claiming commits dispatching BEFORE invoking the adapter.
    /// Unknown outcomes consume capacity conservatively until reconciled.
    ClaimNext => claim_next(now: i64, limits: TaskLimits) -> Result<Option<Dispatch>>;
    /// Local runtime: dispatch only the explicitly selected owner's task.
    ClaimTask => claim_task(owner: PrincipalId, id: TaskId, now: i64, limits: TaskLimits) -> Result<Option<Dispatch>>;
    AcknowledgeDispatch => acknowledge_dispatch(owner: PrincipalId, id: TaskId, token: &DispatchToken, native_turn: &str, now: i64) -> Result<()>;
    /// Tracks a native wait; this never approves anything or extends the deadline.
    SetApprovalWait => set_approval_wait(owner: PrincipalId, id: TaskId, token: &DispatchToken, waiting: bool, now: i64) -> Result<()>;
    /// Returns durable intent, not evidence that a native process stopped.
    RequestCancellation => request_cancellation(owner: PrincipalId, id: TaskId, now: i64) -> Result<CancelReceipt>;
    /// Persist terminal evidence for precisely the acknowledged native turn.
    Complete => complete(owner: PrincipalId, id: TaskId, token: &DispatchToken, native_turn: &str, completion: Completion, now: i64) -> Result<()>;
    /// Reconcile only recorded native turn identity, using terminal evidence from
    /// a trusted native status/history reader. Never infer correspondence from
    /// timestamps, similar prompts or an agent message. A missing native turn ID
    /// remains unresolved and cannot be completed through this API.
    ReconcileTerminal => reconcile_terminal(owner: PrincipalId, id: TaskId, native_turn: &str, completion: Completion, now: i64) -> Result<()>;
    /// A lost connection or unconfirmed interruption cannot release the session.
    MarkOutcomeUnknown => mark_outcome_unknown(owner: PrincipalId, id: TaskId, token: &DispatchToken, now: i64) -> Result<()>;
    /// Run only after acquiring exclusive local runtime ownership on startup.
    /// Inspectors must not call this merely because they opened a database.
    /// Old workers are fenced; these tasks never return to the dispatch queue.
    RecoverInflight => recover_inflight(now: i64) -> Result<u64>;
    /// Expire queued work safely; running work only receives cancellation intent.
    /// Workers must request native interruption and subsequently persist evidence
    /// or mark an unknown outcome. A timer alone never proves native termination.
    ExpireTasks => expire_tasks(now: i64) -> Result<u64>;
    /// Read-only bounded audit pagination; no prompt, credential or native output data.
    TaskAudit => task_audit(owner: PrincipalId, id: TaskId, after: i64, limit: u32) -> Result<Vec<AuditEvent>>;
    /// Bind after acknowledging the native turn. Reconnection withdraws all old requests.
    OpenReviewConnection => open_review_connection(owner: PrincipalId, id: TaskId, dispatch: &DispatchToken, now: i64) -> Result<ReviewConnection>;
    EnqueueReview => enqueue_review(connection: &ReviewConnection, prompt: &ReviewPrompt, now: i64) -> Result<ApprovalId>;
    /// Operator reads are bounded per task; opening an inspector does not recover workers.
    Reviews => reviews(owner: PrincipalId, task_id: TaskId, now: i64) -> Result<Vec<ReviewRecord>>;
    /// Local operator only. A principal identifier is an ownership scope, not authentication.
    DecideReview => decide_review(owner: PrincipalId, id: ApprovalId, response: &ReviewResponse, now: i64) -> Result<()>;
    /// Consume once before writing to the original native connection. No retry after ambiguity.
    TakeReviewResponse => take_review_response(connection: &ReviewConnection, id: ApprovalId, now: i64) -> Result<Option<ReviewResponse>>;
    /// A native resolved notification withdraws the request, even before human response.
    /// It does not prove the native turn has resumed or finished.
    ResolveReview => resolve_review(connection: &ReviewConnection, request_key: &str, now: i64) -> Result<()>;
    /// Runtime control read, including cancellation after grant revocation. This
    /// opaque handle is never an agent credential and cannot be reconstructed.
    CurrentReviewTask => current_review_task(connection: &ReviewConnection) -> Result<TaskRecord>;
    CompleteReviewTurn => complete_review_turn(connection: &ReviewConnection, native_turn: &str, completion: Completion, now: i64) -> Result<()>;
    LoseReviewConnection => lose_review_connection(connection: &ReviewConnection, now: i64) -> Result<()>;
    /// Explicit export requested through an authorized task. File IO is bounded,
    /// but currently synchronous: a future server should call this on a dedicated
    /// blocking worker rather than its async request dispatcher.
    CaptureArtifact => capture_artifact(owner: PrincipalId, task: TaskId, relative: &Path, now: i64) -> Result<Artifact>;
    /// Explicit operator capture after success. Snapshot and result references commit together.
    /// This associates bytes with a task; it does not prove the task created those bytes.
    CaptureCompletedArtifact => capture_completed_artifact(owner: PrincipalId, task: TaskId, relative: &Path, now: i64) -> Result<Artifact>;
    GetArtifact => get_artifact(owner: PrincipalId, request: &GetArtifact, now: i64) -> Result<ArtifactChunk>;
    ListArtifacts => list_artifacts(owner: PrincipalId, task: TaskId, after: Option<ArtifactId>, limit: u32) -> Result<Vec<Artifact>>;
    SaveSubscription => save_subscription(token: &str, input: SubscriptionInput<'_>, now: i64) -> Result<()>;
    RemoveSubscription => remove_subscription(token: &str, id: &str, binding: &str, workspace: WorkspaceId, recipient: ServiceId, now: i64) -> Result<()>;
    /// Lease one event; duplicates after a crash are possible and retain the same event ID.
    ClaimEvent => claim_event(token: &str, binding: &str, now: i64) -> Result<Option<EventDelivery>>;
    FinishEvent => finish_event(delivery: &EventDelivery, accepted: bool, permanent: bool, now: i64) -> Result<()>;
    /// Trusted local administration, not an agent/MCP authorization path. Works after grant revocation.
    ListEventSubscriptions => list_event_subscriptions(owner: bridge_protocol::PrincipalId, workspace: WorkspaceId, recipient: ServiceId, after: Option<&str>, limit: u32, now: i64) -> Result<SubscriptionPage>;
    /// Remove a subscription under local owner authority, even if its service credential expired.
    RemoveEventSubscriptionAsOperator => remove_event_subscription_as_operator(owner: bridge_protocol::PrincipalId, workspace: WorkspaceId, recipient: ServiceId, id: &str, now: i64) -> Result<bool>;
    ValidateLocalWorkspace => validate_local_workspace(owner: PrincipalId, service: ServiceId, workspace: WorkspaceId, root: &WorkspaceRoot) -> Result<(), StoreError>;
    ValidateLocalSession => validate_local_session(owner: PrincipalId, session: SessionId, service: ServiceId, workspace: WorkspaceId, root: &WorkspaceRoot) -> Result<(), StoreError>;
}
