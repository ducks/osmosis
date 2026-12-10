//! Operator-issued local MCP credentials. These are not OAuth access tokens and
//! are not accepted by a public HTTP endpoint. Only digests are persisted.
use crate::{SqliteStore, StoreError, permissions::authorize};
use bridge_core::workspace::Permission;
use bridge_protocol::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{Row, Sqlite, Transaction};
type Result<T> = std::result::Result<T, StoreError>;
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CredentialScope {
    pub owner: PrincipalId,
    pub service_id: ServiceId,
    pub workspace_id: WorkspaceId,
    /// Only this destination may receive messages. None disables sending.
    pub send_to: Option<ServiceId>,
    /// Read only this credential's service mailbox, not its outgoing destination.
    pub can_read: bool,
    pub expires_ms: i64,
}
/// Deliberately neither Debug nor Serialize. Disclosure must be explicit.
pub struct IssuedCredential {
    pub id: CredentialId,
    secret: String,
}
impl IssuedCredential {
    /// Construct only after the backend atomically authorizes and persists issuance.
    pub fn from_backend(id: CredentialId, secret: String) -> Self {
        Self { id, secret }
    }

    pub fn secret(&self) -> &str {
        &self.secret
    }
}
pub(crate) enum MailboxActor<'a> {
    Owner(PrincipalId),
    Credential(&'a str),
}
fn unauthenticated() -> StoreError {
    BridgeError::new(
        ErrorCode::Unauthenticated,
        "Credential is invalid, expired or revoked",
    )
    .into()
}
fn digest(secret: &str) -> Result<String> {
    if secret.len() != 73
        || !secret.starts_with("osmosis1_")
        || !secret[9..].bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(unauthenticated());
    }
    Ok(format!("{:x}", Sha256::digest(secret.as_bytes())))
}
fn parse<T: serde::de::DeserializeOwned>(s: String) -> Result<T> {
    Ok(serde_json::from_value(serde_json::Value::String(s))?)
}
async fn lookup(
    tx: &mut Transaction<'_, Sqlite>,
    token: &str,
    now: i64,
) -> Result<CredentialScope> {
    if now < 0 {
        return Err(unauthenticated());
    }
    let row=sqlx::query("SELECT owner,service_id,workspace_id,send_to,can_read,expires_ms FROM mailbox_credentials WHERE token_hash=? AND revoked_ms IS NULL AND issued_ms<=? AND expires_ms>?")
        .bind(digest(token)?).bind(now).bind(now).fetch_optional(&mut **tx).await?.ok_or_else(unauthenticated)?;
    Ok(CredentialScope {
        owner: parse(row.try_get("owner")?)?,
        service_id: parse(row.try_get("service_id")?)?,
        workspace_id: parse(row.try_get("workspace_id")?)?,
        send_to: row
            .try_get::<Option<String>, _>("send_to")?
            .map(parse)
            .transpose()?,
        can_read: row.try_get("can_read")?,
        expires_ms: row.try_get("expires_ms")?,
    })
}
async fn grants(tx: &mut Transaction<'_, Sqlite>, scope: &CredentialScope) -> Result<()> {
    for permission in [Permission::Read, Permission::Message] {
        authorize(
            tx,
            scope.owner,
            scope.service_id,
            scope.workspace_id,
            permission,
        )
        .await?;
    }
    Ok(())
}
pub(crate) async fn authenticate(
    tx: &mut Transaction<'_, Sqlite>,
    actor: MailboxActor<'_>,
    workspace: WorkspaceId,
    recipient: ServiceId,
    sending: bool,
    now: i64,
) -> Result<(PrincipalId, Option<ServiceId>)> {
    match actor {
        MailboxActor::Owner(owner) => Ok((owner, None)),
        MailboxActor::Credential(token) => {
            let scope = lookup(tx, token, now).await?;
            if scope.workspace_id != workspace
                || (sending && scope.send_to != Some(recipient))
                || (!sending && (!scope.can_read || scope.service_id != recipient))
            {
                return Err(StoreError::Denied);
            }
            grants(tx, &scope).await?;
            Ok((scope.owner, Some(scope.service_id)))
        }
    }
}
impl SqliteStore {
    /// Trusted operator only; never expose issuance or revocation to agents.
    pub async fn issue_mailbox_credential(
        &self,
        scope: &CredentialScope,
        now: i64,
    ) -> Result<IssuedCredential> {
        if now < 0 || scope.expires_ms <= now || (!scope.can_read && scope.send_to.is_none()) {
            return Err(BridgeError::invalid("Invalid credential scope or expiry").into());
        }
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        grants(&mut tx, scope).await?;
        if let Some(recipient) = scope.send_to {
            for permission in [Permission::Read, Permission::Message] {
                authorize(
                    &mut tx,
                    scope.owner,
                    recipient,
                    scope.workspace_id,
                    permission,
                )
                .await?;
            }
        }
        // Two independently generated UUID v4 values provide 244 random bits.
        let secret = format!(
            "osmosis1_{}{}",
            CredentialId::new().to_string().replace('-', ""),
            CredentialId::new().to_string().replace('-', "")
        );
        let id = CredentialId::new();
        sqlx::query("INSERT INTO mailbox_credentials(id,token_hash,owner,service_id,workspace_id,send_to,can_read,issued_ms,expires_ms) VALUES (?,?,?,?,?,?,?,?,?)")
            .bind(id.to_string()).bind(digest(&secret)?).bind(scope.owner.to_string()).bind(scope.service_id.to_string()).bind(scope.workspace_id.to_string()).bind(scope.send_to.map(|s|s.to_string())).bind(scope.can_read).bind(now).bind(scope.expires_ms).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO credential_audit(credential_id,owner,action,timestamp_ms) VALUES (?,?,'issued',?)").bind(id.to_string()).bind(scope.owner.to_string()).bind(now).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(IssuedCredential { id, secret })
    }
    pub async fn revoke_mailbox_credential(
        &self,
        owner: PrincipalId,
        id: CredentialId,
        now: i64,
    ) -> Result<()> {
        if now < 0 {
            return Err(BridgeError::invalid("Invalid timestamp").into());
        }
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let exists: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM mailbox_credentials WHERE id=? AND owner=?")
                .bind(id.to_string())
                .bind(owner.to_string())
                .fetch_one(&mut *tx)
                .await?;
        if exists != 1 {
            return Err(StoreError::Denied);
        }
        let changed=sqlx::query("UPDATE mailbox_credentials SET revoked_ms=? WHERE id=? AND owner=? AND revoked_ms IS NULL").bind(now).bind(id.to_string()).bind(owner.to_string()).execute(&mut *tx).await?;
        if changed.rows_affected() == 1 {
            sqlx::query("INSERT INTO credential_audit(credential_id,owner,action,timestamp_ms) VALUES (?,?,'revoked',?)").bind(id.to_string()).bind(owner.to_string()).bind(now).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }
    /// Metadata only, with current revocation, expiry and source grants checked.
    /// Call-time operations repeat authentication inside their own transaction.
    pub async fn mailbox_credential_scope(&self, token: &str, now: i64) -> Result<CredentialScope> {
        let mut tx = self.pool.begin().await?;
        let scope = lookup(&mut tx, token, now).await?;
        grants(&mut tx, &scope).await?;
        tx.commit().await?;
        Ok(scope)
    }
}
