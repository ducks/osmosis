//! Durable worker primitives. Only trusted local runtime code may use these APIs.
//! Enqueue requires upstream execution/workspace authorization; ownership here is
//! defense in depth, not a substitute for grants. No method invokes an adapter.
use crate::{SqliteStore, StoreError, permissions::authorize_session};
use bridge_core::task::permits;
use bridge_core::workspace::Permission;
use bridge_protocol::{requests::TaskSubmission, *};
use sha2::{Digest, Sha256};
use sqlx::{Row, Sqlite, Transaction, sqlite::SqliteRow};

type Result<T> = std::result::Result<T, StoreError>;

#[derive(Debug, Clone, Copy)]
pub struct TaskLimits {
    pub queued: u32,
    pub executing: u32,
}
impl Default for TaskLimits {
    fn default() -> Self {
        Self {
            queued: 100,
            executing: 2,
        }
    }
}
impl TaskLimits {
    fn validate(self) -> Result<()> {
        if self.queued == 0 || self.queued > 10_000 || self.executing == 0 || self.executing > 64 {
            return Err(BridgeError::invalid("Invalid task limits").into());
        }
        Ok(())
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CancellationReason {
    User,
    Deadline,
}
#[derive(Debug, Clone)]
pub struct TaskRecord {
    pub receipt: TaskReceipt,
    pub owner: PrincipalId,
    pub service_id: ServiceId,
    pub submission: TaskSubmission,
    pub created_ms: i64,
    pub deadline_ms: i64,
    pub native_turn_id: Option<String>,
    pub cancellation: Option<CancellationReason>,
    pub result: Option<TaskResult>,
}
/// Opaque worker fencing token. Never expose this in tool responses or logs.
#[derive(Clone)]
pub struct DispatchToken(String);
impl DispatchToken {
    /// Backend-issued fencing value. Possession alone is never authorization.
    pub fn from_backend(value: String) -> Self {
        Self(value)
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
pub struct Dispatch {
    pub task: TaskRecord,
    pub token: DispatchToken,
}
#[derive(Debug, Clone)]
pub enum Completion {
    Succeeded {
        summary: String,
        artifacts: Vec<ArtifactId>,
        changes: Vec<String>,
        changes_complete: bool,
    },
    Failed {
        error: BridgeError,
    },
    Interrupted,
}
#[derive(Debug)]
pub struct AuditEvent {
    pub sequence: i64,
    pub action: String,
    pub state: TaskState,
    pub timestamp_ms: i64,
}

fn decode<T: serde::de::DeserializeOwned>(value: String) -> Result<T> {
    Ok(serde_json::from_value(serde_json::Value::String(value))?)
}
pub(crate) fn record(row: &SqliteRow) -> Result<TaskRecord> {
    let reason: Option<String> = row.try_get("cancel_reason")?;
    let result: Option<String> = row.try_get("result_json")?;
    Ok(TaskRecord {
        receipt: TaskReceipt {
            task_id: decode(row.try_get("id")?)?,
            session_id: decode(row.try_get("session_id")?)?,
            state: decode(row.try_get("state")?)?,
        },
        owner: decode(row.try_get("owner")?)?,
        service_id: decode(row.try_get("service_id")?)?,
        submission: serde_json::from_str(row.try_get("request_json")?)?,
        created_ms: row.try_get("created_ms")?,
        deadline_ms: row.try_get("deadline_ms")?,
        native_turn_id: row.try_get("native_turn_id")?,
        cancellation: reason.map(|r| {
            if r == "deadline" {
                CancellationReason::Deadline
            } else {
                CancellationReason::User
            }
        }),
        result: result.map(|s| serde_json::from_str(&s)).transpose()?,
    })
}
fn state_name(state: TaskState) -> Result<String> {
    Ok(serde_json::to_value(state)?
        .as_str()
        .expect("state serializes to a string")
        .to_owned())
}
pub(crate) fn timestamp(now: i64) -> Result<()> {
    if now < 0 {
        return Err(BridgeError::invalid("Timestamp must be nonnegative").into());
    }
    Ok(())
}
fn transition(from: TaskState, to: TaskState) -> Result<()> {
    if !permits(from, to) {
        return Err(BridgeError::new(
            ErrorCode::InvalidTransition,
            "Illegal task state transition",
        )
        .into());
    }
    Ok(())
}
pub(crate) async fn audit(
    tx: &mut Transaction<'_, Sqlite>,
    task: &TaskRecord,
    action: &str,
    state: TaskState,
    now: i64,
) -> Result<()> {
    sqlx::query("INSERT INTO audit_events(task_id, owner, action, state, timestamp_ms) VALUES (?, ?, ?, ?, ?)")
        .bind(task.receipt.task_id.to_string()).bind(task.owner.to_string()).bind(action).bind(state_name(state)?).bind(now).execute(&mut **tx).await?;
    if state.is_terminal() && !task.receipt.state.is_terminal() {
        crate::project_updates::enqueue(tx, task, state, now).await?;
    }
    Ok(())
}
pub(crate) async fn owned(
    tx: &mut Transaction<'_, Sqlite>,
    owner: PrincipalId,
    id: TaskId,
) -> Result<SqliteRow> {
    sqlx::query("SELECT * FROM tasks WHERE id = ? AND owner = ?")
        .bind(id.to_string())
        .bind(owner.to_string())
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(StoreError::Denied)
}
pub(crate) fn fence(row: &SqliteRow, token: &DispatchToken) -> Result<()> {
    let current: Option<String> = row.try_get("dispatch_token")?;
    if current.as_deref() != Some(token.0.as_str()) {
        return Err(BridgeError::new(
            ErrorCode::StaleDispatch,
            "Dispatch token is no longer valid",
        )
        .into());
    }
    Ok(())
}

pub(crate) async fn persist_completion(
    tx: &mut Transaction<'_, Sqlite>,
    task: &TaskRecord,
    native_turn: &str,
    completion: Completion,
    now: i64,
    action: &str,
) -> Result<()> {
    if task.native_turn_id.as_deref() != Some(native_turn) {
        return Err(BridgeError::new(
            ErrorCode::InvalidRequest,
            "Native turn does not match the task",
        )
        .into());
    }
    let next = match &completion {
        Completion::Succeeded { .. } => TaskState::Succeeded,
        Completion::Failed { .. } => TaskState::Failed,
        Completion::Interrupted if task.cancellation == Some(CancellationReason::Deadline) => {
            TaskState::TimedOut
        }
        Completion::Interrupted => TaskState::Cancelled,
    };
    transition(task.receipt.state, next)?;
    let receipt = TaskReceipt {
        state: next,
        ..task.receipt.clone()
    };
    let result = match completion {
        Completion::Succeeded {
            summary,
            artifacts,
            changes,
            changes_complete,
        } => TaskResult::Complete {
            receipt,
            summary,
            artifacts,
            changes,
            changes_complete,
        },
        Completion::Failed { error } => TaskResult::Error { receipt, error },
        Completion::Interrupted => TaskResult::Error {
            receipt,
            error: BridgeError::new(
                if next == TaskState::TimedOut {
                    ErrorCode::DeadlineExceeded
                } else {
                    ErrorCode::Cancelled
                },
                "Native turn was interrupted",
            ),
        },
    };
    validate_size(&result, 1024 * 1024)?;
    sqlx::query("UPDATE tasks SET state = ?, result_json = ?, dispatch_token = NULL WHERE id = ?")
        .bind(state_name(next)?)
        .bind(serde_json::to_string(&result)?)
        .bind(task.receipt.task_id.to_string())
        .execute(&mut **tx)
        .await?;
    audit(tx, task, action, next, now).await?;
    Ok(())
}

impl SqliteStore {
    /// Commit a receipt before any native side effect. The caller must already have
    /// authorized execution and artifact/context access. Replays return current state.
    pub async fn enqueue_authorized(
        &self,
        owner: PrincipalId,
        submission: &TaskSubmission,
        now: i64,
        limits: TaskLimits,
    ) -> Result<TaskReceipt> {
        self.enqueue_mode(owner, submission, now, limits, true)
            .await
    }
    /// Return only an existing authorized retry; never create a new task/session.
    pub async fn replay_submission(
        &self,
        owner: PrincipalId,
        submission: &TaskSubmission,
        now: i64,
    ) -> Result<TaskReceipt> {
        self.enqueue_mode(owner, submission, now, TaskLimits::default(), false)
            .await
    }
    async fn enqueue_mode(
        &self,
        owner: PrincipalId,
        submission: &TaskSubmission,
        now: i64,
        limits: TaskLimits,
        allow_new: bool,
    ) -> Result<TaskReceipt> {
        timestamp(now)?;
        limits.validate()?;
        submission.validate()?;
        let deadline = now
            .checked_add(i64::from(submission.timeout_seconds()) * 1000)
            .ok_or_else(|| BridgeError::invalid("Deadline overflow"))?;
        // Struct -> Value normalizes object-key ordering before hashing; array order is significant.
        let json = serde_json::to_string(&serde_json::to_value(submission)?)?;
        let hash = format!("{:x}", Sha256::digest(json.as_bytes()));
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let service_id: Option<String> = sqlx::query_scalar(
            "SELECT service_id FROM session_mappings WHERE id = ? AND owner = ?",
        )
        .bind(submission.session_id().to_string())
        .bind(owner.to_string())
        .fetch_optional(&mut *tx)
        .await?;
        let service_id = service_id.ok_or(StoreError::Denied)?;
        authorize_session(&mut tx, owner, submission.session_id(), Permission::Execute).await?;
        let artifacts = match submission {
            TaskSubmission::Delegate(r) => &r.context.artifacts,
            TaskSubmission::Resume(r) => &r.context.artifacts,
        };
        for artifact in artifacts {
            let session: Option<String> = sqlx::query_scalar("SELECT t.session_id FROM artifacts a JOIN tasks t ON t.id=a.task_id WHERE a.id=? AND a.owner=?")
                .bind(artifact.to_string()).bind(owner.to_string()).fetch_optional(&mut *tx).await?;
            authorize_session(
                &mut tx,
                owner,
                decode(session.ok_or(StoreError::Denied)?)?,
                Permission::Artifact,
            )
            .await?;
        }
        let existing = sqlx::query(
            "SELECT * FROM tasks WHERE owner = ? AND operation = ? AND idempotency_key = ?",
        )
        .bind(owner.to_string())
        .bind(submission.operation())
        .bind(submission.idempotency_key())
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(row) = existing {
            let previous: String = row.try_get("request_hash")?;
            if previous != hash {
                return Err(BridgeError::new(
                    ErrorCode::IdempotencyConflict,
                    "Idempotency key was used with different content",
                )
                .into());
            }
            let task = record(&row)?;
            tx.commit().await?;
            return Ok(task.receipt);
        }
        if !allow_new {
            return Err(BridgeError::new(
                ErrorCode::NotFound,
                "No matching prior submission exists",
            )
            .into());
        }
        if let TaskSubmission::Resume(request) = submission {
            let parent = record(&owned(&mut tx, owner, request.parent_task_id).await?)?;
            if parent.receipt.session_id != request.session_id
                || !parent.receipt.state.is_terminal()
            {
                return Err(BridgeError::invalid(
                    "Follow-up requires a terminal parent in the same session",
                )
                .into());
            }
        }
        let reserved: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tasks WHERE session_id = ? AND state NOT IN ('succeeded','failed','cancelled','timed_out')")
            .bind(submission.session_id().to_string()).fetch_one(&mut *tx).await?;
        if reserved > 0 {
            return Err(BridgeError::new(
                ErrorCode::SessionBusy,
                "Session has an active or unresolved task",
            )
            .into());
        }
        let queued: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tasks WHERE state = 'queued'")
            .fetch_one(&mut *tx)
            .await?;
        if queued >= i64::from(limits.queued) {
            return Err(
                BridgeError::new(ErrorCode::QueueFull, "Task queue is full; retry later").into(),
            );
        }
        let id = TaskId::new();
        sqlx::query("INSERT INTO tasks(id, owner, session_id, service_id, operation, idempotency_key, request_hash, request_json, state, created_ms, deadline_ms) VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'queued', ?, ?)")
            .bind(id.to_string()).bind(owner.to_string()).bind(submission.session_id().to_string()).bind(&service_id).bind(submission.operation()).bind(submission.idempotency_key()).bind(hash).bind(json).bind(now).bind(deadline).execute(&mut *tx).await?;
        let task = record(&owned(&mut tx, owner, id).await?)?;
        audit(&mut tx, &task, "submitted", TaskState::Queued, now).await?;
        tx.commit().await?;
        Ok(task.receipt)
    }
    pub async fn task(&self, owner: PrincipalId, id: TaskId) -> Result<Option<TaskRecord>> {
        sqlx::query("SELECT t.* FROM tasks t JOIN session_mappings s ON s.id=t.session_id WHERE t.id = ? AND t.owner = ? AND EXISTS (SELECT 1 FROM workspace_grants g WHERE g.owner=t.owner AND g.service_id=t.service_id AND g.workspace_id=s.workspace_id AND g.permission='read')")
            .bind(id.to_string())
            .bind(owner.to_string())
            .fetch_optional(&self.pool)
            .await?
            .as_ref()
            .map(record)
            .transpose()
    }
    /// Local runtime only. Claiming commits dispatching BEFORE invoking the adapter.
    /// Unknown outcomes consume capacity conservatively until reconciled.
    pub async fn claim_next(&self, now: i64, limits: TaskLimits) -> Result<Option<Dispatch>> {
        self.claim_target(now, limits, None).await
    }
    /// Local runtime: dispatch only the explicitly selected owner's task.
    pub async fn claim_task(
        &self,
        owner: PrincipalId,
        id: TaskId,
        now: i64,
        limits: TaskLimits,
    ) -> Result<Option<Dispatch>> {
        self.claim_target(now, limits, Some((owner, id))).await
    }
    async fn claim_target(
        &self,
        now: i64,
        limits: TaskLimits,
        target: Option<(PrincipalId, TaskId)>,
    ) -> Result<Option<Dispatch>> {
        timestamp(now)?;
        limits.validate()?;
        self.expire_tasks(now).await?;
        self.reject_revoked_queued(now).await?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let active: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tasks WHERE state IN ('dispatching','running','waiting_for_approval','reconciling','outcome_unknown')").fetch_one(&mut *tx).await?;
        if active >= i64::from(limits.executing) {
            tx.commit().await?;
            return Ok(None);
        }
        let row = sqlx::query("SELECT * FROM tasks WHERE state = 'queued' AND deadline_ms > ? AND (? IS NULL OR (owner=? AND id=?)) ORDER BY created_ms, id LIMIT 1")
            .bind(now).bind(target.map(|(_,id)|id.to_string())).bind(target.map(|(owner,_)|owner.to_string())).bind(target.map(|(_,id)|id.to_string())).fetch_optional(&mut *tx).await?;
        let Some(row) = row else {
            tx.commit().await?;
            return Ok(None);
        };
        let mut task = record(&row)?;
        authorize_session(
            &mut tx,
            task.owner,
            task.receipt.session_id,
            Permission::Execute,
        )
        .await?;
        transition(task.receipt.state, TaskState::Dispatching)?;
        let token = DispatchToken(TaskId::new().to_string());
        sqlx::query("UPDATE tasks SET state = 'dispatching', dispatch_token = ? WHERE id = ?")
            .bind(&token.0)
            .bind(task.receipt.task_id.to_string())
            .execute(&mut *tx)
            .await?;
        task.receipt.state = TaskState::Dispatching;
        audit(
            &mut tx,
            &task,
            "dispatch_claimed",
            TaskState::Dispatching,
            now,
        )
        .await?;
        tx.commit().await?;
        Ok(Some(Dispatch { task, token }))
    }
    pub async fn acknowledge_dispatch(
        &self,
        owner: PrincipalId,
        id: TaskId,
        token: &DispatchToken,
        native_turn: &str,
        now: i64,
    ) -> Result<()> {
        timestamp(now)?;
        if native_turn.trim().is_empty() || native_turn.len() > 256 {
            return Err(BridgeError::invalid("Invalid native turn ID").into());
        }
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let row = owned(&mut tx, owner, id).await?;
        fence(&row, token)?;
        let task = record(&row)?;
        if task.receipt.state == TaskState::Running
            && task.native_turn_id.as_deref() == Some(native_turn)
        {
            tx.commit().await?;
            return Ok(());
        }
        if task.receipt.state != TaskState::Dispatching {
            return Err(BridgeError::new(
                ErrorCode::InvalidTransition,
                "Task is not awaiting dispatch acknowledgement",
            )
            .into());
        }
        transition(task.receipt.state, TaskState::Running)?;
        sqlx::query("UPDATE tasks SET state = 'running', native_turn_id = ? WHERE id = ?")
            .bind(native_turn)
            .bind(id.to_string())
            .execute(&mut *tx)
            .await?;
        audit(
            &mut tx,
            &task,
            "dispatch_acknowledged",
            TaskState::Running,
            now,
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }
    /// Tracks a native wait; this never approves anything or extends the deadline.
    pub async fn set_approval_wait(
        &self,
        owner: PrincipalId,
        id: TaskId,
        token: &DispatchToken,
        waiting: bool,
        now: i64,
    ) -> Result<()> {
        timestamp(now)?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let row = owned(&mut tx, owner, id).await?;
        fence(&row, token)?;
        let task = record(&row)?;
        let next = if waiting {
            TaskState::WaitingForApproval
        } else {
            TaskState::Running
        };
        let expected = if waiting {
            TaskState::Running
        } else {
            TaskState::WaitingForApproval
        };
        if task.receipt.state != expected || task.cancellation.is_some() || now >= task.deadline_ms
        {
            return Err(BridgeError::new(
                ErrorCode::InvalidTransition,
                "Approval wait is no longer actionable",
            )
            .into());
        }
        transition(task.receipt.state, next)?;
        sqlx::query("UPDATE tasks SET state = ? WHERE id = ?")
            .bind(state_name(next)?)
            .bind(id.to_string())
            .execute(&mut *tx)
            .await?;
        audit(&mut tx, &task, "approval_wait_changed", next, now).await?;
        tx.commit().await?;
        Ok(())
    }
    /// Returns durable intent, not evidence that a native process stopped.
    pub async fn request_cancellation(
        &self,
        owner: PrincipalId,
        id: TaskId,
        now: i64,
    ) -> Result<CancelReceipt> {
        timestamp(now)?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let task = record(&owned(&mut tx, owner, id).await?)?;
        if task.receipt.state.is_terminal() {
            tx.commit().await?;
            return Ok(CancelReceipt {
                task_id: id,
                cancellation_requested: false,
            });
        }
        if task.cancellation.is_none() {
            let next = if task.receipt.state == TaskState::Queued {
                TaskState::Cancelled
            } else {
                task.receipt.state
            };
            let result = if next == TaskState::Cancelled {
                transition(task.receipt.state, next)?;
                Some(serde_json::to_string(&TaskResult::Error {
                    receipt: TaskReceipt {
                        state: next,
                        ..task.receipt.clone()
                    },
                    error: BridgeError::new(ErrorCode::Cancelled, "Task cancelled before dispatch"),
                })?)
            } else {
                None
            };
            sqlx::query(
                "UPDATE tasks SET state = ?, cancel_reason = 'user', result_json = ? WHERE id = ?",
            )
            .bind(state_name(next)?)
            .bind(result)
            .bind(id.to_string())
            .execute(&mut *tx)
            .await?;
            audit(&mut tx, &task, "cancellation_requested", next, now).await?;
        }
        tx.commit().await?;
        Ok(CancelReceipt {
            task_id: id,
            cancellation_requested: true,
        })
    }
    /// Persist terminal evidence for precisely the acknowledged native turn.
    pub async fn complete(
        &self,
        owner: PrincipalId,
        id: TaskId,
        token: &DispatchToken,
        native_turn: &str,
        completion: Completion,
        now: i64,
    ) -> Result<()> {
        timestamp(now)?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let row = owned(&mut tx, owner, id).await?;
        fence(&row, token)?;
        let task = record(&row)?;
        persist_completion(
            &mut tx,
            &task,
            native_turn,
            completion,
            now,
            "native_terminal_evidence",
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }
    /// Reconcile only recorded native turn identity, using terminal evidence from
    /// a trusted native status/history reader. Never infer correspondence from
    /// timestamps, similar prompts or an agent message. A missing native turn ID
    /// remains unresolved and cannot be completed through this API.
    pub async fn reconcile_terminal(
        &self,
        owner: PrincipalId,
        id: TaskId,
        native_turn: &str,
        completion: Completion,
        now: i64,
    ) -> Result<()> {
        timestamp(now)?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let mut task = record(&owned(&mut tx, owner, id).await?)?;
        if task.receipt.state == TaskState::OutcomeUnknown {
            transition(task.receipt.state, TaskState::Reconciling)?;
            task.receipt.state = TaskState::Reconciling;
        }
        if task.receipt.state != TaskState::Reconciling {
            return Err(BridgeError::new(
                ErrorCode::InvalidTransition,
                "Task does not require reconciliation",
            )
            .into());
        }
        persist_completion(
            &mut tx,
            &task,
            native_turn,
            completion,
            now,
            "reconciled_terminal_evidence",
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }
    /// A lost connection or unconfirmed interruption cannot release the session.
    pub async fn mark_outcome_unknown(
        &self,
        owner: PrincipalId,
        id: TaskId,
        token: &DispatchToken,
        now: i64,
    ) -> Result<()> {
        timestamp(now)?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let row = owned(&mut tx, owner, id).await?;
        fence(&row, token)?;
        let task = record(&row)?;
        transition(task.receipt.state, TaskState::OutcomeUnknown)?;
        sqlx::query(
            "UPDATE tasks SET state = 'outcome_unknown', dispatch_token = NULL WHERE id = ?",
        )
        .bind(id.to_string())
        .execute(&mut *tx)
        .await?;
        audit(
            &mut tx,
            &task,
            "outcome_unknown",
            TaskState::OutcomeUnknown,
            now,
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }
    /// Run only after acquiring exclusive local runtime ownership on startup.
    /// Inspectors must not call this merely because they opened a database.
    /// Old workers are fenced; these tasks never return to the dispatch queue.
    pub async fn recover_inflight(&self, now: i64) -> Result<u64> {
        timestamp(now)?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let rows = sqlx::query(
            "SELECT * FROM tasks WHERE state IN ('dispatching','running','waiting_for_approval')",
        )
        .fetch_all(&mut *tx)
        .await?;
        for row in &rows {
            let task = record(row)?;
            transition(task.receipt.state, TaskState::Reconciling)?;
            sqlx::query(
                "UPDATE tasks SET state = 'reconciling', dispatch_token = NULL WHERE id = ?",
            )
            .bind(task.receipt.task_id.to_string())
            .execute(&mut *tx)
            .await?;
            audit(
                &mut tx,
                &task,
                "restart_reconciliation_required",
                TaskState::Reconciling,
                now,
            )
            .await?;
        }
        tx.commit().await?;
        Ok(rows.len() as u64)
    }
    /// Expire queued work safely; running work only receives cancellation intent.
    /// Workers must request native interruption and subsequently persist evidence
    /// or mark an unknown outcome. A timer alone never proves native termination.
    pub async fn expire_tasks(&self, now: i64) -> Result<u64> {
        timestamp(now)?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let rows = sqlx::query("SELECT * FROM tasks WHERE deadline_ms <= ? AND state NOT IN ('succeeded','failed','cancelled','timed_out') AND cancel_reason IS NULL").bind(now).fetch_all(&mut *tx).await?;
        for row in &rows {
            let task = record(row)?;
            let next = if task.receipt.state == TaskState::Queued {
                TaskState::TimedOut
            } else {
                task.receipt.state
            };
            let result = if next == TaskState::TimedOut {
                transition(task.receipt.state, next)?;
                Some(serde_json::to_string(&TaskResult::Error {
                    receipt: TaskReceipt {
                        state: next,
                        ..task.receipt.clone()
                    },
                    error: BridgeError::new(
                        ErrorCode::DeadlineExceeded,
                        "Task expired before dispatch",
                    ),
                })?)
            } else {
                None
            };
            sqlx::query("UPDATE tasks SET state = ?, cancel_reason = 'deadline', result_json = ? WHERE id = ?").bind(state_name(next)?).bind(result).bind(task.receipt.task_id.to_string()).execute(&mut *tx).await?;
            audit(&mut tx, &task, "deadline_exceeded", next, now).await?;
        }
        tx.commit().await?;
        Ok(rows.len() as u64)
    }
    async fn reject_revoked_queued(&self, now: i64) -> Result<()> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let rows = sqlx::query("SELECT t.* FROM tasks t JOIN session_mappings s ON s.id=t.session_id WHERE t.state='queued' AND NOT EXISTS (SELECT 1 FROM workspace_grants g WHERE g.owner=t.owner AND g.workspace_id=s.workspace_id AND g.service_id=t.service_id AND g.permission='execute')").fetch_all(&mut *tx).await?;
        for row in &rows {
            let task = record(row)?;
            transition(task.receipt.state, TaskState::Failed)?;
            let result = TaskResult::Error {
                receipt: TaskReceipt {
                    state: TaskState::Failed,
                    ..task.receipt.clone()
                },
                error: BridgeError::new(
                    ErrorCode::PermissionDenied,
                    "Execution grant is unavailable",
                ),
            };
            sqlx::query("UPDATE tasks SET state='failed',result_json=? WHERE id=?")
                .bind(serde_json::to_string(&result)?)
                .bind(task.receipt.task_id.to_string())
                .execute(&mut *tx)
                .await?;
            audit(
                &mut tx,
                &task,
                "dispatch_authorization_denied",
                TaskState::Failed,
                now,
            )
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }
    /// Read-only bounded audit pagination; no prompt, credential or native output data.
    pub async fn task_audit(
        &self,
        owner: PrincipalId,
        id: TaskId,
        after: i64,
        limit: u32,
    ) -> Result<Vec<AuditEvent>> {
        if after < 0 || limit == 0 || limit > MAX_PAGE_SIZE {
            return Err(BridgeError::invalid("Invalid audit pagination").into());
        }
        let rows = sqlx::query("SELECT sequence, action, state, timestamp_ms FROM audit_events WHERE owner = ? AND task_id = ? AND sequence > ? AND EXISTS (SELECT 1 FROM tasks t JOIN session_mappings s ON s.id=t.session_id JOIN workspace_grants g ON g.owner=t.owner AND g.service_id=t.service_id AND g.workspace_id=s.workspace_id WHERE t.id=audit_events.task_id AND g.permission='read') ORDER BY sequence LIMIT ?")
            .bind(owner.to_string()).bind(id.to_string()).bind(after).bind(limit).fetch_all(&self.pool).await?;
        rows.iter()
            .map(|r| {
                Ok(AuditEvent {
                    sequence: r.try_get("sequence")?,
                    action: r.try_get("action")?,
                    state: decode(r.try_get("state")?)?,
                    timestamp_ms: r.try_get("timestamp_ms")?,
                })
            })
            .collect()
    }
}
