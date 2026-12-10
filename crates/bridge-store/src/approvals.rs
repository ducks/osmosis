//! Trusted local operator/runtime API. Never expose decision methods as agent tools.
//! A response is consumed before transport delivery: ambiguous delivery is not replayed.
use crate::{
    SqliteStore, StoreError,
    permissions::authorize_session,
    tasks::{self, DispatchToken, TaskRecord},
};
use bridge_core::workspace::Permission;
use bridge_protocol::{approvals::*, *};
use serde::Serialize;
use sqlx::{Row, Sqlite, Transaction};
type Result<T> = std::result::Result<T, StoreError>;

/// A single live native connection. Not serializable, printable, or recoverable.
pub struct ReviewConnection {
    owner: PrincipalId,
    task: TaskId,
    id: String,
    dispatch: DispatchToken,
}
impl ReviewConnection {
    /// Backend-owned identity; every use must validate scope and fencing in storage.
    pub fn from_backend(
        owner: PrincipalId,
        task: TaskId,
        id: String,
        dispatch: DispatchToken,
    ) -> Self {
        Self {
            owner,
            task,
            id,
            dispatch,
        }
    }
    pub fn owner(&self) -> PrincipalId {
        self.owner
    }
    pub fn task(&self) -> TaskId {
        self.task
    }
    pub fn connection_id(&self) -> &str {
        &self.id
    }
    pub fn dispatch(&self) -> &DispatchToken {
        &self.dispatch
    }
}
#[derive(Debug, Serialize)]
pub struct ReviewRecord {
    pub id: ApprovalId,
    pub task_id: TaskId,
    pub prompt: ReviewPrompt,
    /// Effective status; stale pending/decided requests are reported as invalidated.
    pub state: String,
    pub created_ms: i64,
    pub deadline_ms: i64,
}
async fn live(
    tx: &mut Transaction<'_, Sqlite>,
    owner: PrincipalId,
    task_id: TaskId,
    connection: &str,
    now: i64,
) -> Result<TaskRecord> {
    tasks::timestamp(now)?;
    let row = tasks::owned(tx, owner, task_id).await?;
    let task = tasks::record(&row)?;
    let current: Option<String> = sqlx::query_scalar("SELECT c.connection_id FROM approval_connections c JOIN tasks t ON t.id=c.task_id WHERE c.task_id=? AND c.dispatch_token=t.dispatch_token")
        .bind(task_id.to_string()).fetch_optional(&mut **tx).await?;
    if current.as_deref() != Some(connection)
        || !matches!(
            task.receipt.state,
            TaskState::Running | TaskState::WaitingForApproval
        )
        || task.cancellation.is_some()
        || now >= task.deadline_ms
    {
        return Err(BridgeError::new(
            ErrorCode::StaleDispatch,
            "Native request is no longer actionable",
        )
        .into());
    }
    authorize_session(tx, owner, task.receipt.session_id, Permission::Execute).await?;
    Ok(task)
}
impl SqliteStore {
    /// Bind after acknowledging the native turn. Reconnection withdraws all old requests.
    pub async fn open_review_connection(
        &self,
        owner: PrincipalId,
        id: TaskId,
        dispatch: &DispatchToken,
        now: i64,
    ) -> Result<ReviewConnection> {
        tasks::timestamp(now)?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let row = tasks::owned(&mut tx, owner, id).await?;
        tasks::fence(&row, dispatch)?;
        let token: String = row.try_get("dispatch_token")?;
        let connection = ApprovalId::new().to_string();
        sqlx::query("INSERT INTO approval_connections(task_id,connection_id,dispatch_token) VALUES (?,?,?) ON CONFLICT(task_id) DO UPDATE SET connection_id=excluded.connection_id,dispatch_token=excluded.dispatch_token")
            .bind(id.to_string()).bind(&connection).bind(token).execute(&mut *tx).await?;
        let task = live(&mut tx, owner, id, &connection, now).await?;
        sqlx::query("UPDATE approval_requests SET state='invalidated' WHERE task_id=? AND state IN ('pending','decided','consumed')").bind(id.to_string()).execute(&mut *tx).await?;
        tasks::audit(
            &mut tx,
            &task,
            "review_connection_bound",
            task.receipt.state,
            now,
        )
        .await?;
        tx.commit().await?;
        Ok(ReviewConnection {
            owner,
            task: id,
            id: connection,
            dispatch: dispatch.clone(),
        })
    }
    pub async fn enqueue_review(
        &self,
        connection: &ReviewConnection,
        prompt: &ReviewPrompt,
        now: i64,
    ) -> Result<ApprovalId> {
        prompt.validate()?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let row = tasks::owned(&mut tx, connection.owner, connection.task).await?;
        tasks::fence(&row, &connection.dispatch)?;
        let task = live(
            &mut tx,
            connection.owner,
            connection.task,
            &connection.id,
            now,
        )
        .await?;
        let native: String =
            sqlx::query_scalar("SELECT native_id FROM session_mappings WHERE id=?")
                .bind(task.receipt.session_id.to_string())
                .fetch_one(&mut *tx)
                .await?;
        if native != prompt.native_session
            || task.native_turn_id.as_deref() != Some(&prompt.native_turn)
        {
            return Err(StoreError::Denied);
        }
        let json = serde_json::to_string(prompt)?;
        if let Some(row) = sqlx::query("SELECT id,prompt_json FROM approval_requests WHERE task_id=? AND connection_id=? AND request_key=?")
            .bind(connection.task.to_string()).bind(&connection.id).bind(&prompt.request_key).fetch_optional(&mut *tx).await? {
            if row.get::<String,_>("prompt_json") != json { return Err(BridgeError::new(ErrorCode::IdempotencyConflict, "Native request ID reused with different content").into()); }
            let id = serde_json::from_value(serde_json::Value::String(row.try_get("id")?))?;
            tx.commit().await?; return Ok(id);
        }
        let count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM approval_requests WHERE task_id=?")
                .bind(connection.task.to_string())
                .fetch_one(&mut *tx)
                .await?;
        if count >= 100 {
            return Err(BridgeError::new(ErrorCode::QueueFull, "Task review limit reached").into());
        }
        let id = ApprovalId::new();
        sqlx::query("INSERT INTO approval_requests(id,task_id,connection_id,request_key,prompt_json,state,created_ms) VALUES (?,?,?,?,?,'pending',?)")
            .bind(id.to_string()).bind(connection.task.to_string()).bind(&connection.id).bind(&prompt.request_key).bind(json).bind(now).execute(&mut *tx).await?;
        sqlx::query("UPDATE tasks SET state='waiting_for_approval' WHERE id=?")
            .bind(connection.task.to_string())
            .execute(&mut *tx)
            .await?;
        tasks::audit(
            &mut tx,
            &task,
            "native_review_requested",
            TaskState::WaitingForApproval,
            now,
        )
        .await?;
        tx.commit().await?;
        Ok(id)
    }
    /// Operator reads are bounded per task; opening an inspector does not recover workers.
    pub async fn reviews(
        &self,
        owner: PrincipalId,
        task_id: TaskId,
        now: i64,
    ) -> Result<Vec<ReviewRecord>> {
        tasks::timestamp(now)?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let task = tasks::record(&tasks::owned(&mut tx, owner, task_id).await?)?;
        authorize_session(&mut tx, owner, task.receipt.session_id, Permission::Read).await?;
        let rows = sqlx::query(
            "SELECT * FROM approval_requests WHERE task_id=? ORDER BY created_ms,id LIMIT 100",
        )
        .bind(task_id.to_string())
        .fetch_all(&mut *tx)
        .await?;
        let mut result = Vec::new();
        for row in rows {
            let mut state: String = row.try_get("state")?;
            if matches!(state.as_str(), "pending" | "decided" | "consumed") {
                match live(&mut tx, owner, task_id, row.try_get("connection_id")?, now).await {
                    Ok(_) => (),
                    Err(StoreError::Denied | StoreError::Task(_)) => state = "invalidated".into(),
                    Err(e) => return Err(e),
                }
            }
            result.push(ReviewRecord {
                id: serde_json::from_value(serde_json::Value::String(row.try_get("id")?))?,
                task_id,
                prompt: serde_json::from_str(row.try_get("prompt_json")?)?,
                state,
                created_ms: row.try_get("created_ms")?,
                deadline_ms: task.deadline_ms,
            });
        }
        tx.commit().await?;
        Ok(result)
    }
    /// Local operator only. A principal identifier is an ownership scope, not authentication.
    pub async fn decide_review(
        &self,
        owner: PrincipalId,
        id: ApprovalId,
        response: &ReviewResponse,
        now: i64,
    ) -> Result<()> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let row = sqlx::query("SELECT r.* FROM approval_requests r JOIN tasks t ON t.id=r.task_id WHERE r.id=? AND t.owner=?").bind(id.to_string()).bind(owner.to_string()).fetch_optional(&mut *tx).await?.ok_or(StoreError::Denied)?;
        let task_id = serde_json::from_value(serde_json::Value::String(row.try_get("task_id")?))?;
        let task = live(&mut tx, owner, task_id, row.try_get("connection_id")?, now).await?;
        authorize_session(&mut tx, owner, task.receipt.session_id, Permission::Read).await?;
        if row.get::<String, _>("state") != "pending" {
            return Err(StoreError::Denied);
        }
        let prompt: ReviewPrompt = serde_json::from_str(row.try_get("prompt_json")?)?;
        prompt.validate_response(response)?;
        sqlx::query("UPDATE approval_requests SET state='decided',response_json=? WHERE id=?")
            .bind(serde_json::to_string(response)?)
            .bind(id.to_string())
            .execute(&mut *tx)
            .await?;
        tasks::audit(
            &mut tx,
            &task,
            "operator_review_decided",
            task.receipt.state,
            now,
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }
    /// Consume once before writing to the original native connection. No retry after ambiguity.
    pub async fn take_review_response(
        &self,
        connection: &ReviewConnection,
        id: ApprovalId,
        now: i64,
    ) -> Result<Option<ReviewResponse>> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let task = live(
            &mut tx,
            connection.owner,
            connection.task,
            &connection.id,
            now,
        )
        .await?;
        let response: Option<String> = sqlx::query_scalar("SELECT response_json FROM approval_requests WHERE id=? AND task_id=? AND connection_id=? AND state='decided'").bind(id.to_string()).bind(connection.task.to_string()).bind(&connection.id).fetch_optional(&mut *tx).await?;
        let Some(response) = response else {
            tx.commit().await?;
            return Ok(None);
        };
        sqlx::query("UPDATE approval_requests SET state='consumed' WHERE id=?")
            .bind(id.to_string())
            .execute(&mut *tx)
            .await?;
        tasks::audit(
            &mut tx,
            &task,
            "review_response_consumed",
            task.receipt.state,
            now,
        )
        .await?;
        tx.commit().await?;
        Ok(Some(serde_json::from_str(&response)?))
    }
    /// A native resolved notification withdraws the request, even before human response.
    /// It does not prove the native turn has resumed or finished.
    pub async fn resolve_review(
        &self,
        connection: &ReviewConnection,
        request_key: &str,
        now: i64,
    ) -> Result<()> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let task = live(
            &mut tx,
            connection.owner,
            connection.task,
            &connection.id,
            now,
        )
        .await?;
        let changed = sqlx::query("UPDATE approval_requests SET state='resolved' WHERE task_id=? AND connection_id=? AND request_key=? AND state IN ('pending','decided','consumed')").bind(connection.task.to_string()).bind(&connection.id).bind(request_key).execute(&mut *tx).await?.rows_affected();
        if changed > 0 {
            tasks::audit(
                &mut tx,
                &task,
                "native_review_resolved",
                task.receipt.state,
                now,
            )
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

// Runtime finalization must fence the connection as well as the task dispatch:
// reconnecting within a dispatch must not let the old stream finish the task.
async fn current(
    tx: &mut Transaction<'_, Sqlite>,
    connection: &ReviewConnection,
) -> Result<TaskRecord> {
    let row = tasks::owned(tx, connection.owner, connection.task).await?;
    tasks::fence(&row, &connection.dispatch)?;
    let id: Option<String> =
        sqlx::query_scalar("SELECT connection_id FROM approval_connections WHERE task_id=?")
            .bind(connection.task.to_string())
            .fetch_optional(&mut **tx)
            .await?;
    if id.as_deref() != Some(&connection.id) {
        return Err(
            BridgeError::new(ErrorCode::StaleDispatch, "Native connection was replaced").into(),
        );
    }
    tasks::record(&row)
}
impl SqliteStore {
    /// Runtime control read, including cancellation after grant revocation. This
    /// opaque handle is never an agent credential and cannot be reconstructed.
    pub async fn current_review_task(&self, connection: &ReviewConnection) -> Result<TaskRecord> {
        let mut tx = self.pool.begin().await?;
        let task = current(&mut tx, connection).await?;
        tx.commit().await?;
        Ok(task)
    }
    pub async fn complete_review_turn(
        &self,
        connection: &ReviewConnection,
        native_turn: &str,
        completion: tasks::Completion,
        now: i64,
    ) -> Result<()> {
        tasks::timestamp(now)?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let task = current(&mut tx, connection).await?;
        tasks::persist_completion(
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
    pub async fn lose_review_connection(
        &self,
        connection: &ReviewConnection,
        now: i64,
    ) -> Result<()> {
        tasks::timestamp(now)?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let task = current(&mut tx, connection).await?;
        if !bridge_core::task::permits(task.receipt.state, TaskState::OutcomeUnknown) {
            return Err(BridgeError::new(
                ErrorCode::InvalidTransition,
                "Task cannot lose a live native connection",
            )
            .into());
        }
        sqlx::query("UPDATE tasks SET state='outcome_unknown',dispatch_token=NULL WHERE id=?")
            .bind(connection.task.to_string())
            .execute(&mut *tx)
            .await?;
        tasks::audit(
            &mut tx,
            &task,
            "native_connection_lost",
            TaskState::OutcomeUnknown,
            now,
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }
}
