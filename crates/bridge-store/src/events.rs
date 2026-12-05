//! Subscription persistence. Callback secrets live only in the private state DB.
use crate::{
    Store, StoreError,
    credentials::{MailboxActor, authenticate},
};
use bridge_protocol::{ServiceId, WorkspaceId};
use sqlx::Row;
type Result<T> = std::result::Result<T, StoreError>;

/// Verified by ingress before persistence; never derive Debug for signing material.
pub struct SubscriptionInput<'a> {
    pub id: &'a str,
    pub binding: &'a str,
    pub workspace: WorkspaceId,
    pub recipient: ServiceId,
    pub callback: &'a str,
    pub secret: &'a str,
    pub expires_ms: i64,
}
pub struct EventDelivery {
    pub subscription_id: String,
    pub revision: i64,
    pub callback: String,
    pub secret: String,
    pub old_secret: Option<String>,
    pub sequence: i64,
    pub message_id: String,
    pub workspace: WorkspaceId,
    pub recipient: ServiceId,
    pub timestamp_ms: i64,
    pub attempt: i64,
}
impl Store {
    pub async fn save_subscription(
        &self,
        token: &str,
        input: SubscriptionInput<'_>,
        now: i64,
    ) -> Result<()> {
        if input.id.len() > 128
            || input.binding.len() > 128
            || input.callback.len() > 2048
            || input.secret.len() > 128
            || input.expires_ms <= now
            || input.expires_ms > now.saturating_add(86_400_000)
        {
            return Err(StoreError::Denied);
        }
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let (owner, _) = authenticate(
            &mut tx,
            MailboxActor::Credential(token),
            input.workspace,
            input.recipient,
            false,
            now,
        )
        .await?;
        // Expired subscriptions are removed only when provisioning, bounding retained secrets.
        sqlx::query("DELETE FROM event_subscriptions WHERE expires_ms<=?")
            .bind(now)
            .execute(&mut *tx)
            .await?;
        let existing = sqlx::query("SELECT binding,owner,workspace_id,recipient,callback FROM event_subscriptions WHERE id=?")
            .bind(input.id).fetch_optional(&mut *tx).await?;
        if let Some(row) = &existing
            && (row.try_get::<String, _>("binding")? != input.binding
                || row.try_get::<String, _>("owner")? != owner.to_string()
                || row.try_get::<String, _>("workspace_id")? != input.workspace.to_string()
                || row.try_get::<String, _>("recipient")? != input.recipient.to_string()
                || row.try_get::<String, _>("callback")? != input.callback)
        {
            return Err(StoreError::Denied);
        }
        if existing.is_none() {
            let count: i64 =
                sqlx::query_scalar("SELECT COUNT(*) FROM event_subscriptions WHERE binding=?")
                    .bind(input.binding)
                    .fetch_one(&mut *tx)
                    .await?;
            if count >= 32 {
                return Err(StoreError::Denied);
            }
        }
        // No replay API: a new subscription starts at the current inbox high-water mark.
        let sequence: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(sequence),0) FROM messages WHERE owner=? AND workspace_id=? AND recipient=?")
            .bind(owner.to_string()).bind(input.workspace.to_string()).bind(input.recipient.to_string()).fetch_one(&mut *tx).await?;
        sqlx::query("INSERT INTO event_subscriptions(id,binding,owner,workspace_id,recipient,callback,secret,expires_ms,last_sequence) VALUES (?,?,?,?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET old_secret=CASE WHEN secret!=excluded.secret THEN secret ELSE old_secret END, rotation_until_ms=CASE WHEN secret!=excluded.secret THEN ? ELSE rotation_until_ms END, secret=excluded.secret, expires_ms=excluded.expires_ms, revision=revision+1")
            .bind(input.id).bind(input.binding).bind(owner.to_string()).bind(input.workspace.to_string()).bind(input.recipient.to_string()).bind(input.callback).bind(input.secret).bind(input.expires_ms).bind(sequence).bind(now.saturating_add(60_000)).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO event_audit(subscription_id,action,timestamp_ms) VALUES (?,'subscribed',?)").bind(input.id).bind(now).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn remove_subscription(
        &self,
        token: &str,
        id: &str,
        binding: &str,
        workspace: WorkspaceId,
        recipient: ServiceId,
        now: i64,
    ) -> Result<()> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        authenticate(
            &mut tx,
            MailboxActor::Credential(token),
            workspace,
            recipient,
            false,
            now,
        )
        .await?;
        sqlx::query("DELETE FROM event_subscriptions WHERE id=? AND binding=? AND workspace_id=? AND recipient=?")
            .bind(id).bind(binding).bind(workspace.to_string()).bind(recipient.to_string()).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO event_audit(subscription_id,action,timestamp_ms) VALUES (?,'unsubscribed',?)").bind(id).bind(now).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
    /// Lease one event; duplicates after a crash are possible and retain the same event ID.
    pub async fn claim_event(
        &self,
        token: &str,
        binding: &str,
        now: i64,
    ) -> Result<Option<EventDelivery>> {
        let scope = self.mailbox_credential_scope(token, now).await?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        authenticate(
            &mut tx,
            MailboxActor::Credential(token),
            scope.workspace_id,
            scope.service_id,
            false,
            now,
        )
        .await?;
        sqlx::query("UPDATE event_subscriptions SET old_secret=NULL WHERE rotation_until_ms<=?")
            .bind(now)
            .execute(&mut *tx)
            .await?;
        let row = sqlx::query("SELECT s.*,m.sequence AS message_sequence,m.id AS message_id,a.timestamp_ms AS message_time FROM event_subscriptions s JOIN messages m ON m.owner=s.owner AND m.workspace_id=s.workspace_id AND m.recipient=s.recipient AND m.sequence=(SELECT MIN(sequence) FROM messages WHERE owner=s.owner AND workspace_id=s.workspace_id AND recipient=s.recipient AND sequence>s.last_sequence) JOIN message_audit a ON a.message_id=m.id WHERE s.binding=? AND s.owner=? AND s.workspace_id=? AND s.recipient=? AND s.disabled=0 AND s.attempts<5 AND s.expires_ms>? AND s.next_attempt_ms<=? ORDER BY s.next_attempt_ms,s.id LIMIT 1")
            .bind(binding).bind(scope.owner.to_string()).bind(scope.workspace_id.to_string()).bind(scope.service_id.to_string()).bind(now).bind(now).fetch_optional(&mut *tx).await?;
        let Some(row) = row else {
            tx.commit().await?;
            return Ok(None);
        };
        let id: String = row.try_get("id")?;
        let revision: i64 = row.try_get::<i64, _>("revision")? + 1;
        let attempt: i64 = row.try_get::<i64, _>("attempts")? + 1;
        sqlx::query(
            "UPDATE event_subscriptions SET revision=?,attempts=?,next_attempt_ms=? WHERE id=?",
        )
        .bind(revision)
        .bind(attempt)
        .bind(now.saturating_add(30_000))
        .bind(&id)
        .execute(&mut *tx)
        .await?;
        sqlx::query("INSERT INTO event_audit(subscription_id,action,timestamp_ms) VALUES (?,'delivery_attempt',?)")
            .bind(&id).bind(now).execute(&mut *tx).await?;
        let event = EventDelivery {
            subscription_id: id,
            revision,
            callback: row.try_get("callback")?,
            secret: row.try_get("secret")?,
            old_secret: row.try_get("old_secret")?,
            sequence: row.try_get("message_sequence")?,
            message_id: row.try_get("message_id")?,
            timestamp_ms: row.try_get("message_time")?,
            workspace: scope.workspace_id,
            recipient: scope.service_id,
            attempt,
        };
        tx.commit().await?;
        Ok(Some(event))
    }
    pub async fn finish_event(
        &self,
        delivery: &EventDelivery,
        accepted: bool,
        permanent: bool,
        now: i64,
    ) -> Result<()> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let disabled = permanent || (!accepted && delivery.attempt >= 5);
        let delay = 1000_i64.saturating_mul(1_i64 << delivery.attempt.min(8));
        let changed = sqlx::query("UPDATE event_subscriptions SET last_sequence=CASE WHEN ? THEN ? ELSE last_sequence END,attempts=CASE WHEN ? THEN 0 ELSE attempts END,next_attempt_ms=?,disabled=? WHERE id=? AND revision=?")
            .bind(accepted).bind(delivery.sequence).bind(accepted).bind(if accepted {now} else {now.saturating_add(delay)}).bind(disabled).bind(&delivery.subscription_id).bind(delivery.revision).execute(&mut *tx).await?.rows_affected();
        if changed == 1 {
            sqlx::query(
                "INSERT INTO event_audit(subscription_id,action,timestamp_ms) VALUES (?,?,?)",
            )
            .bind(&delivery.subscription_id)
            .bind(if accepted {
                "delivered"
            } else if disabled {
                "delivery_stopped"
            } else {
                "delivery_retry"
            })
            .bind(now)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }
}
