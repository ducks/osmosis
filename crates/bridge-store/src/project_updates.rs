//! Operator-authorized task-result routing. Mailbox insertion and outbox progress
//! share one transaction: no network effects, prompt dispatch, or implicit grants.
use crate::{
    SqliteStore, StoreError,
    credentials::MailboxActor,
    messages::{MailboxLimits, send_in_transaction},
    permissions::authorize,
    tasks::TaskRecord,
};
use bridge_core::workspace::Permission;
use bridge_protocol::{requests::SendMessage, *};
use serde::{Deserialize, Serialize};
use sqlx::{Acquire, Row, Sqlite, Transaction};
type Result<T> = std::result::Result<T, StoreError>;

fn default_attempts() -> u32 {
    5
}
fn default_delay() -> u64 {
    1000
}
fn default_summary() -> usize {
    8192
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectSubscription {
    /// Operator-selected stable name, unique within the owner. Routing is immutable.
    pub id: String,
    pub workspace_id: WorkspaceId,
    pub source_service: ServiceId,
    pub recipient: ServiceId,
    #[serde(default = "default_attempts")]
    pub max_attempts: u32,
    #[serde(default = "default_delay")]
    pub retry_delay_ms: u64,
    #[serde(default = "default_summary")]
    pub summary_bytes: usize,
}
impl ProjectSubscription {
    pub fn validate(&self) -> Result<()> {
        valid_id(&self.id)?;
        if !(1..=20).contains(&self.max_attempts)
            || !(100..=60_000).contains(&self.retry_delay_ms)
            || !(128..=8192).contains(&self.summary_bytes)
        {
            return Err(BridgeError::invalid("Invalid project subscription limits").into());
        }
        Ok(())
    }
}
fn valid_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(BridgeError::invalid("Invalid project subscription identifier").into());
    }
    Ok(())
}
fn timestamp(now: i64) -> Result<()> {
    if now < 0 {
        return Err(BridgeError::invalid("Invalid timestamp").into());
    }
    Ok(())
}

#[derive(Debug, Serialize)]
pub struct ProjectUpdate {
    pub sequence: i64,
    pub subscription_id: String,
    pub task_id: TaskId,
    pub status: String,
    pub attempts: u32,
    pub next_attempt_ms: i64,
    pub message_id: Option<MessageId>,
    /// Fixed diagnostic code only; no payloads or database errors.
    pub reason: Option<String>,
}
#[derive(Debug, Serialize)]
pub struct ProjectUpdatePage {
    pub enabled: bool,
    pub pending: i64,
    pub published: i64,
    pub stopped: i64,
    pub items: Vec<ProjectUpdate>,
    pub next_cursor: Option<i64>,
}
fn decode<T: serde::de::DeserializeOwned>(s: String) -> Result<T> {
    Ok(serde_json::from_value(serde_json::Value::String(s))?)
}
fn record(row: &sqlx::sqlite::SqliteRow) -> Result<ProjectUpdate> {
    Ok(ProjectUpdate {
        sequence: row.try_get("sequence")?,
        subscription_id: row.try_get("subscription_id")?,
        task_id: decode(row.try_get("task_id")?)?,
        status: row.try_get("status")?,
        attempts: row.try_get("attempts")?,
        next_attempt_ms: row.try_get("next_attempt_ms")?,
        message_id: row
            .try_get::<Option<String>, _>("message_id")?
            .map(decode)
            .transpose()?,
        reason: row.try_get("reason")?,
    })
}
async fn grants(
    tx: &mut Transaction<'_, Sqlite>,
    owner: PrincipalId,
    route: &ProjectSubscription,
) -> Result<()> {
    authorize(
        tx,
        owner,
        route.source_service,
        route.workspace_id,
        Permission::Read,
    )
    .await?;
    for permission in [Permission::Read, Permission::Message] {
        authorize(tx, owner, route.recipient, route.workspace_id, permission).await?;
    }
    Ok(())
}
fn bounded(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.into();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n[summary truncated]", &text[..end])
}

/// Called within the terminal task transaction. No routing means no publication.
/// Snapshot only bounded result text; never export task prompts or native history.
pub(crate) async fn enqueue(
    tx: &mut Transaction<'_, Sqlite>,
    task: &TaskRecord,
    state: TaskState,
    now: i64,
) -> Result<()> {
    let rows = sqlx::query("SELECT p.document FROM project_subscriptions p JOIN session_mappings s ON s.workspace_id=p.workspace_id WHERE p.owner=? AND p.source_service=? AND p.enabled=1 AND s.id=? AND s.owner=p.owner")
        .bind(task.owner.to_string()).bind(task.service_id.to_string()).bind(task.receipt.session_id.to_string()).fetch_all(&mut **tx).await?;
    if rows.is_empty() {
        return Ok(());
    }
    let result: Option<String> =
        sqlx::query_scalar("SELECT result_json FROM tasks WHERE id=? AND owner=?")
            .bind(task.receipt.task_id.to_string())
            .bind(task.owner.to_string())
            .fetch_one(&mut **tx)
            .await?;
    let result: Option<TaskResult> = result.map(|s| serde_json::from_str(&s)).transpose()?;
    for row in rows {
        let route: ProjectSubscription =
            serde_json::from_str(&row.try_get::<String, _>("document")?)?;
        let (summary, artifacts) = match &result {
            Some(TaskResult::Complete {
                summary, artifacts, ..
            }) => (bounded(summary, route.summary_bytes), artifacts.clone()),
            Some(TaskResult::Error { error, .. }) => {
                (bounded(&error.message, route.summary_bytes), vec![])
            }
            _ => ("No terminal result body is available".into(), vec![]),
        };
        let state = serde_json::to_value(state)?;
        let request = SendMessage {
            workspace_id: route.workspace_id,
            recipient: route.recipient,
            correlation_id: CorrelationId::new(),
            session_id: Some(task.receipt.session_id),
            task_id: Some(task.receipt.task_id),
            parent_message_id: None,
            body: MessagePayload::Result(MessageBody {
                text: format!(
                    "Bridge-generated task update: {}\n{}",
                    state.as_str().unwrap_or("unknown"),
                    summary
                ),
            }),
            artifacts,
            idempotency_key: format!("project-update:{}", MessageId::new()),
        };
        // Oversized artifact metadata stops publication, never task completion.
        let invalid = request.validate().is_err();
        sqlx::query("INSERT INTO project_updates(owner,subscription_id,task_id,request_json,status,next_attempt_ms,reason,created_ms,updated_ms) VALUES (?,?,?,?,?,?,?,?,?) ON CONFLICT(owner,subscription_id,task_id) DO NOTHING")
            .bind(task.owner.to_string()).bind(&route.id).bind(task.receipt.task_id.to_string()).bind(serde_json::to_string(&request)?)
            .bind(if invalid { "stopped" } else { "pending" }).bind(now).bind(if invalid { Some("invalid_update") } else { None })
            .bind(now).bind(now).execute(&mut **tx).await?;
    }
    Ok(())
}

impl SqliteStore {
    pub async fn configure_project_subscription(
        &self,
        owner: PrincipalId,
        subscription: &ProjectSubscription,
        now: i64,
    ) -> Result<bool> {
        subscription.validate()?;
        timestamp(now)?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        grants(&mut tx, owner, subscription).await?;
        if let Some(row) =
            sqlx::query("SELECT document,enabled FROM project_subscriptions WHERE owner=? AND id=?")
                .bind(owner.to_string())
                .bind(&subscription.id)
                .fetch_optional(&mut *tx)
                .await?
        {
            let stored: ProjectSubscription =
                serde_json::from_str(&row.try_get::<String, _>("document")?)?;
            if stored != *subscription {
                return Err(BridgeError::invalid(
                    "Subscription identity already has different configuration",
                )
                .into());
            }
            return Ok(row.try_get("enabled")?);
        }
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM project_subscriptions WHERE owner=? AND workspace_id=? AND source_service=? AND enabled=1")
            .bind(owner.to_string()).bind(subscription.workspace_id.to_string()).bind(subscription.source_service.to_string()).fetch_one(&mut *tx).await?;
        if count >= 32 {
            return Err(BridgeError::new(
                ErrorCode::QueueFull,
                "Project subscription limit reached",
            )
            .into());
        }
        sqlx::query("INSERT INTO project_subscriptions(owner,id,workspace_id,source_service,recipient,document,enabled) VALUES (?,?,?,?,?,?,1)")
            .bind(owner.to_string()).bind(&subscription.id).bind(subscription.workspace_id.to_string()).bind(subscription.source_service.to_string()).bind(subscription.recipient.to_string()).bind(serde_json::to_string(subscription)?).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO project_subscription_audit(owner,subscription_id,action,timestamp_ms) VALUES (?,?,'configured',?)")
            .bind(owner.to_string()).bind(&subscription.id).bind(now).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(true)
    }
    pub async fn disable_project_subscription(
        &self,
        owner: PrincipalId,
        id: &str,
        now: i64,
    ) -> Result<bool> {
        valid_id(id)?;
        timestamp(now)?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let changed = sqlx::query(
            "UPDATE project_subscriptions SET enabled=0 WHERE owner=? AND id=? AND enabled=1",
        )
        .bind(owner.to_string())
        .bind(id)
        .execute(&mut *tx)
        .await?
        .rows_affected()
            == 1;
        if changed {
            sqlx::query("UPDATE project_updates SET status='stopped',reason='subscription_disabled',updated_ms=? WHERE owner=? AND subscription_id=? AND status='pending'")
                .bind(now).bind(owner.to_string()).bind(id).execute(&mut *tx).await?;
            sqlx::query("INSERT INTO project_subscription_audit(owner,subscription_id,action,timestamp_ms) VALUES (?,?,'disabled',?)")
                .bind(owner.to_string()).bind(id).bind(now).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(changed)
    }
    /// Owner inspection still works after grant revocation; returns no result bodies.
    pub async fn project_updates(
        &self,
        owner: PrincipalId,
        id: &str,
        after: i64,
        limit: u32,
    ) -> Result<ProjectUpdatePage> {
        valid_id(id)?;
        if after < 0 || limit == 0 || limit > MAX_PAGE_SIZE {
            return Err(BridgeError::invalid("Invalid pagination").into());
        }
        let mut tx = self.pool.begin().await?;
        let enabled: bool =
            sqlx::query_scalar("SELECT enabled FROM project_subscriptions WHERE owner=? AND id=?")
                .bind(owner.to_string())
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or(StoreError::Denied)?;
        let counts = sqlx::query("SELECT COALESCE(SUM(status='pending'),0) pending, COALESCE(SUM(status='published'),0) published, COALESCE(SUM(status='stopped'),0) stopped FROM project_updates WHERE owner=? AND subscription_id=?")
            .bind(owner.to_string()).bind(id).fetch_one(&mut *tx).await?;
        let mut rows = sqlx::query("SELECT * FROM project_updates WHERE owner=? AND subscription_id=? AND sequence>? ORDER BY sequence LIMIT ?")
            .bind(owner.to_string()).bind(id).bind(after).bind(limit+1).fetch_all(&mut *tx).await?;
        let more = rows.len() > limit as usize;
        if more {
            rows.pop();
        }
        let items = rows.iter().map(record).collect::<Result<Vec<_>>>()?;
        let next_cursor = if more {
            items.last().map(|v| v.sequence)
        } else {
            None
        };
        tx.commit().await?;
        Ok(ProjectUpdatePage {
            enabled,
            pending: counts.try_get("pending")?,
            published: counts.try_get("published")?,
            stopped: counts.try_get("stopped")?,
            items,
            next_cursor,
        })
    }
    pub async fn publish_project_update(
        &self,
        owner: PrincipalId,
        workspace: WorkspaceId,
        source: ServiceId,
        now: i64,
        limits: MailboxLimits,
    ) -> Result<Option<ProjectUpdate>> {
        timestamp(now)?;
        if limits.max_messages == 0 || limits.max_messages > 100_000 {
            return Err(BridgeError::invalid("Invalid mailbox quota").into());
        }
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let Some(row) = sqlx::query("SELECT u.*,p.document FROM project_updates u JOIN project_subscriptions p ON p.owner=u.owner AND p.id=u.subscription_id WHERE u.owner=? AND p.workspace_id=? AND p.source_service=? AND p.enabled=1 AND u.status='pending' AND u.next_attempt_ms<=? ORDER BY u.sequence LIMIT 1")
            .bind(owner.to_string()).bind(workspace.to_string()).bind(source.to_string()).bind(now).fetch_optional(&mut *tx).await? else { return Ok(None); };
        let update = record(&row)?;
        let route: ProjectSubscription =
            serde_json::from_str(&row.try_get::<String, _>("document")?)?;
        let request: SendMessage =
            serde_json::from_str(&row.try_get::<String, _>("request_json")?)?;
        let mut savepoint = tx.begin().await?;
        let publication = async {
            grants(&mut savepoint, owner, &route).await?;
            send_in_transaction(
                &mut savepoint,
                MailboxActor::Owner(owner),
                &request,
                now,
                limits,
            )
            .await
        }
        .await;
        let attempts = update.attempts + 1;
        let (status, message_id, reason) = match publication {
            Ok(message) => {
                savepoint.commit().await?;
                ("published", Some(message.id.to_string()), None)
            }
            Err(error) => {
                savepoint.rollback().await?;
                let retry = matches!(&error, StoreError::Task(e) if e.code == ErrorCode::QueueFull);
                let reason = if retry {
                    "mailbox_full"
                } else {
                    match error {
                        StoreError::Denied => "permission_denied",
                        StoreError::Task(_) => "publication_rejected",
                        other => return Err(other), // transaction failure preserves the pending record
                    }
                };
                (
                    if retry && attempts < route.max_attempts {
                        "pending"
                    } else {
                        "stopped"
                    },
                    None,
                    Some(reason),
                )
            }
        };
        let delay = route
            .retry_delay_ms
            .saturating_mul(1u64 << (attempts - 1).min(20))
            .min(3_600_000);
        sqlx::query("UPDATE project_updates SET status=?,message_id=?,reason=?,attempts=?,next_attempt_ms=?,updated_ms=? WHERE sequence=?")
            .bind(status).bind(message_id).bind(reason).bind(attempts).bind(now.saturating_add(delay as i64)).bind(now).bind(update.sequence).execute(&mut *tx).await?;
        let row = sqlx::query("SELECT * FROM project_updates WHERE sequence=?")
            .bind(update.sequence)
            .fetch_one(&mut *tx)
            .await?;
        let result = record(&row)?;
        tx.commit().await?;
        Ok(Some(result))
    }
}
