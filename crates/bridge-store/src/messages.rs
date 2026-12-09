//! Pull-only mailbox. Trusted ingress supplies the authenticated principal and
//! clock. Messages never invoke an adapter, change a grant or authorize execution.
use crate::credentials::{MailboxActor, authenticate};
use crate::{
    SqliteStore, StoreError,
    permissions::{authorize, authorize_session},
};
use bridge_core::workspace::Permission;
use bridge_protocol::{
    requests::{ReadMessages, SendMessage},
    *,
};
use sha2::{Digest, Sha256};
use sqlx::{Row, Sqlite, Transaction};
type Result<T> = std::result::Result<T, StoreError>;
/// Supplied by trusted runtime configuration, never by an agent request.
#[derive(Debug, Clone, Copy)]
pub struct MailboxLimits {
    pub max_messages: u32,
}
impl Default for MailboxLimits {
    fn default() -> Self {
        Self { max_messages: 1000 }
    }
}

async fn references(
    tx: &mut Transaction<'_, Sqlite>,
    owner: PrincipalId,
    request: &SendMessage,
) -> Result<()> {
    let workspace = request.workspace_id;
    if let Some(session) = request.session_id {
        let found: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM session_mappings WHERE id=? AND owner=? AND workspace_id=?",
        )
        .bind(session.to_string())
        .bind(owner.to_string())
        .bind(workspace.to_string())
        .fetch_one(&mut **tx)
        .await?;
        if found != 1 {
            return Err(StoreError::Denied);
        }
        authorize_session(tx, owner, session, Permission::Read).await?;
    }
    if let Some(task) = request.task_id {
        let session = request
            .session_id
            .ok_or_else(|| BridgeError::invalid("Task messages require a session"))?;
        let found: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM tasks WHERE id=? AND owner=? AND session_id=?",
        )
        .bind(task.to_string())
        .bind(owner.to_string())
        .bind(session.to_string())
        .fetch_one(&mut **tx)
        .await?;
        if found != 1 {
            return Err(StoreError::Denied);
        }
    }
    if let Some(parent) = request.parent_message_id {
        let document: String = sqlx::query_scalar(
            "SELECT document FROM messages WHERE id=? AND owner=? AND workspace_id=?",
        )
        .bind(parent.to_string())
        .bind(owner.to_string())
        .bind(workspace.to_string())
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(StoreError::Denied)?;
        let parent: Message = serde_json::from_str(&document)?;
        authorize(tx, owner, parent.recipient, workspace, Permission::Read).await?;
        authorize(tx, owner, parent.recipient, workspace, Permission::Message).await?;
        if parent.correlation_id != request.correlation_id
            || parent.session_id != request.session_id
        {
            return Err(BridgeError::invalid("Message lineage does not match parent").into());
        }
    }
    let nested = match &request.body {
        MessagePayload::Task(bundle) => bundle.artifacts.as_slice(),
        _ => &[],
    };
    for id in request.artifacts.iter().chain(nested) {
        authorize(
            tx,
            owner,
            request.recipient,
            workspace,
            Permission::Artifact,
        )
        .await?;
        let session: String = sqlx::query_scalar("SELECT t.session_id FROM artifacts a JOIN tasks t ON t.id=a.task_id JOIN session_mappings s ON s.id=t.session_id WHERE a.id=? AND a.owner=? AND t.owner=? AND s.owner=? AND s.workspace_id=?")
            .bind(id.to_string()).bind(owner.to_string()).bind(owner.to_string()).bind(owner.to_string()).bind(workspace.to_string()).fetch_optional(&mut **tx).await?.ok_or(StoreError::Denied)?;
        let session: SessionId = serde_json::from_value(serde_json::Value::String(session))?;
        authorize_session(tx, owner, session, Permission::Artifact).await?;
    }
    Ok(())
}
fn as_request(message: &Message) -> SendMessage {
    SendMessage {
        workspace_id: message.workspace_id,
        recipient: message.recipient,
        correlation_id: message.correlation_id,
        session_id: message.session_id,
        task_id: message.task_id,
        parent_message_id: message.parent_message_id,
        body: message.body.clone(),
        artifacts: message.artifacts.clone(),
        idempotency_key: String::new(),
    }
}
impl SqliteStore {
    /// Owner-only ingress for now. A future service credential must be bound to
    /// this principal by authentication, never by a sender field in the payload.
    pub async fn send_message(
        &self,
        owner: PrincipalId,
        request: &SendMessage,
        now: i64,
    ) -> Result<Message> {
        self.send_message_with_limits(owner, request, now, MailboxLimits::default())
            .await
    }
    /// All writers must use the same operator-configured quota. Lowering it does
    /// not evict existing messages or break idempotent retries.
    pub async fn send_message_with_limits(
        &self,
        owner: PrincipalId,
        request: &SendMessage,
        now: i64,
        limits: MailboxLimits,
    ) -> Result<Message> {
        self.send_for(MailboxActor::Owner(owner), request, now, limits)
            .await
    }
    pub async fn send_message_with_credential(
        &self,
        token: &str,
        request: &SendMessage,
        now: i64,
        limits: MailboxLimits,
    ) -> Result<Message> {
        self.send_for(MailboxActor::Credential(token), request, now, limits)
            .await
    }
    async fn send_for(
        &self,
        actor: MailboxActor<'_>,
        request: &SendMessage,
        now: i64,
        limits: MailboxLimits,
    ) -> Result<Message> {
        if limits.max_messages == 0 || limits.max_messages > 100_000 {
            return Err(BridgeError::invalid("Invalid mailbox quota").into());
        }
        request.validate()?;
        if now < 0 {
            return Err(BridgeError::invalid("Invalid timestamp").into());
        }
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let (owner, sender_service) = authenticate(
            &mut tx,
            actor,
            request.workspace_id,
            request.recipient,
            true,
            now,
        )
        .await?;
        authorize(
            &mut tx,
            owner,
            request.recipient,
            request.workspace_id,
            Permission::Message,
        )
        .await?;
        authorize(
            &mut tx,
            owner,
            request.recipient,
            request.workspace_id,
            Permission::Read,
        )
        .await?;
        references(&mut tx, owner, request).await?;
        let canonical = match sender_service {
            Some(service) => serde_json::to_vec(
                &serde_json::json!({"sender_service":service,"request":request}),
            )?,
            None => serde_json::to_vec(&serde_json::to_value(request)?)?,
        };
        let key = match sender_service {
            Some(service) => format!(
                "service:{service}:{:x}",
                Sha256::digest(request.idempotency_key.as_bytes())
            ),
            None => request.idempotency_key.clone(),
        };
        let hash = format!("{:x}", Sha256::digest(canonical));
        if let Some(row) = sqlx::query(
            "SELECT request_hash,document FROM messages WHERE owner=? AND idempotency_key=?",
        )
        .bind(owner.to_string())
        .bind(&key)
        .fetch_optional(&mut *tx)
        .await?
        {
            if row.try_get::<String, _>("request_hash")? != hash {
                return Err(BridgeError::new(
                    ErrorCode::IdempotencyConflict,
                    "Message key was used for different content",
                )
                .into());
            }
            let message = serde_json::from_str(&row.try_get::<String, _>("document")?)?;
            tx.commit().await?;
            return Ok(message);
        }
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM messages WHERE owner=? AND workspace_id=? AND recipient=?",
        )
        .bind(owner.to_string())
        .bind(request.workspace_id.to_string())
        .bind(request.recipient.to_string())
        .fetch_one(&mut *tx)
        .await?;
        if count >= i64::from(limits.max_messages) {
            return Err(
                BridgeError::new(ErrorCode::QueueFull, "Mailbox storage limit reached").into(),
            );
        }
        let message = Message {
            schema_version: SCHEMA_VERSION,
            workspace_id: request.workspace_id,
            id: MessageId::new(),
            correlation_id: request.correlation_id,
            sender: owner,
            sender_service,
            recipient: request.recipient,
            session_id: request.session_id,
            task_id: request.task_id,
            parent_message_id: request.parent_message_id,
            timestamp_ms: now as u64,
            body: request.body.clone(),
            artifacts: request.artifacts.clone(),
            delivery_status: DeliveryStatus::Available,
        };
        sqlx::query("INSERT INTO messages(id,owner,workspace_id,recipient,idempotency_key,request_hash,document) VALUES (?,?,?,?,?,?,?)")
            .bind(message.id.to_string()).bind(owner.to_string()).bind(request.workspace_id.to_string()).bind(request.recipient.to_string()).bind(&key).bind(hash).bind(serde_json::to_string(&message)?).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO message_audit(message_id,owner,action,timestamp_ms) VALUES (?,?,'message_stored',?)")
            .bind(message.id.to_string()).bind(owner.to_string()).bind(now).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(message)
    }
    /// Non-consuming reads. Available means retrievable, never delivered to or
    /// acknowledged by a running ChatGPT conversation. Grants renew on each read.
    pub async fn read_messages(
        &self,
        owner: PrincipalId,
        request: &ReadMessages,
    ) -> Result<Page<Message>> {
        self.read_for(MailboxActor::Owner(owner), request, 0).await
    }
    pub async fn read_messages_with_credential(
        &self,
        token: &str,
        request: &ReadMessages,
        now: i64,
    ) -> Result<Page<Message>> {
        self.read_for(MailboxActor::Credential(token), request, now)
            .await
    }
    async fn read_for(
        &self,
        actor: MailboxActor<'_>,
        request: &ReadMessages,
        now: i64,
    ) -> Result<Page<Message>> {
        request.page.validate()?;
        let after = request
            .page
            .cursor
            .as_ref()
            .map(|c| c.parse::<i64>())
            .transpose()
            .map_err(|_| BridgeError::invalid("Invalid mailbox cursor"))?
            .unwrap_or(0);
        if after < 0 {
            return Err(BridgeError::invalid("Invalid mailbox cursor").into());
        }
        let mut tx = self.pool.begin().await?;
        let (owner, _) = authenticate(
            &mut tx,
            actor,
            request.workspace_id,
            request.recipient,
            false,
            now,
        )
        .await?;
        authorize(
            &mut tx,
            owner,
            request.recipient,
            request.workspace_id,
            Permission::Read,
        )
        .await?;
        authorize(
            &mut tx,
            owner,
            request.recipient,
            request.workspace_id,
            Permission::Message,
        )
        .await?;
        let mut rows = sqlx::query("SELECT sequence,document FROM messages WHERE owner=? AND workspace_id=? AND recipient=? AND sequence>? ORDER BY sequence LIMIT ?")
            .bind(owner.to_string()).bind(request.workspace_id.to_string()).bind(request.recipient.to_string()).bind(after).bind(request.page.limit+1).fetch_all(&mut *tx).await?;
        let more = rows.len() > request.page.limit as usize;
        if more {
            rows.pop();
        }
        let next_cursor = if more {
            Some(
                rows.last()
                    .ok_or(StoreError::Denied)?
                    .try_get::<i64, _>("sequence")?
                    .to_string(),
            )
        } else {
            None
        };
        let mut items = Vec::with_capacity(rows.len());
        for row in rows {
            let message: Message = serde_json::from_str(&row.try_get::<String, _>("document")?)?;
            references(&mut tx, owner, &as_request(&message)).await?;
            items.push(message);
        }
        tx.commit().await?;
        Ok(Page {
            items,
            next_cursor,
            coverage:
                "Persisted messages for this authorized workspace and recipient; non-consuming read"
                    .into(),
        })
    }
}
