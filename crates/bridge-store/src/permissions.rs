//! Local-operator configuration APIs. These are not MCP tools and must never be
//! authorized by an agent message. Initial grants support service owners only.
use crate::{SqliteStore, StoreError};
use bridge_core::workspace::{Permission, RootIdentity, WorkspaceRoot};
use bridge_protocol::*;
use sqlx::{Row, Sqlite, Transaction};
type Result<T> = std::result::Result<T, StoreError>;

pub(crate) async fn authorize(
    tx: &mut Transaction<'_, Sqlite>,
    owner: PrincipalId,
    service: ServiceId,
    workspace: WorkspaceId,
    permission: Permission,
) -> Result<()> {
    let exists: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM workspace_grants g JOIN workspaces w ON w.id=g.workspace_id JOIN services s ON s.id=g.service_id WHERE g.owner=? AND g.service_id=? AND g.workspace_id=? AND g.permission=? AND w.owner=g.owner AND s.owner=g.owner")
        .bind(owner.to_string()).bind(service.to_string()).bind(workspace.to_string()).bind(permission.as_str()).fetch_one(&mut **tx).await?;
    if exists != 1 {
        return Err(StoreError::Denied);
    }
    Ok(())
}
pub(crate) async fn authorize_session(
    tx: &mut Transaction<'_, Sqlite>,
    owner: PrincipalId,
    session: SessionId,
    permission: Permission,
) -> Result<RootIdentity> {
    let row = sqlx::query("SELECT w.root_path, w.root_device, w.root_inode FROM session_mappings s JOIN workspaces w ON w.id=s.workspace_id JOIN workspace_grants g ON g.workspace_id=s.workspace_id AND g.owner=s.owner AND g.service_id=s.service_id WHERE s.id=? AND s.owner=? AND w.owner=s.owner AND g.permission=?")
        .bind(session.to_string()).bind(owner.to_string()).bind(permission.as_str()).fetch_optional(&mut **tx).await?.ok_or(StoreError::Denied)?;
    Ok(RootIdentity {
        path: row.try_get("root_path")?,
        device: row.try_get("root_device")?,
        inode: row.try_get("root_inode")?,
    })
}
impl SqliteStore {
    /// Register an explicit root chosen by the trusted local operator. Registration
    /// grants no access. Root replacements need a new workspace, never silent rebinding.
    pub async fn configure_workspace(
        &self,
        owner: PrincipalId,
        id: WorkspaceId,
        root: &WorkspaceRoot,
        now: i64,
    ) -> Result<()> {
        if now < 0 {
            return Err(BridgeError::invalid("Invalid timestamp").into());
        }
        let identity = root.identity();
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query(
            "INSERT INTO workspaces(id,owner,root_path,root_device,root_inode) VALUES (?,?,?,?,?)",
        )
        .bind(id.to_string())
        .bind(owner.to_string())
        .bind(&identity.path)
        .bind(&identity.device)
        .bind(&identity.inode)
        .execute(&mut *tx)
        .await?;
        sqlx::query("INSERT INTO permission_audit(owner,workspace_id,action,timestamp_ms) VALUES (?,?,'workspace_configured',?)")
            .bind(owner.to_string()).bind(id.to_string()).bind(now).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn set_workspace_grant(
        &self,
        owner: PrincipalId,
        workspace: WorkspaceId,
        service: ServiceId,
        permission: Permission,
        enabled: bool,
        now: i64,
    ) -> Result<()> {
        if now < 0 {
            return Err(BridgeError::invalid("Invalid timestamp").into());
        }
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let owned: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM workspaces w, services s WHERE w.id=? AND w.owner=? AND s.id=? AND s.owner=?")
            .bind(workspace.to_string()).bind(owner.to_string()).bind(service.to_string()).bind(owner.to_string()).fetch_one(&mut *tx).await?;
        if owned != 1 {
            return Err(StoreError::Denied);
        }
        let result = if enabled {
            sqlx::query("INSERT OR IGNORE INTO workspace_grants(workspace_id,owner,service_id,permission) VALUES (?,?,?,?)")
                .bind(workspace.to_string()).bind(owner.to_string()).bind(service.to_string()).bind(permission.as_str()).execute(&mut *tx).await?
        } else {
            sqlx::query("DELETE FROM workspace_grants WHERE workspace_id=? AND owner=? AND service_id=? AND permission=?")
                .bind(workspace.to_string()).bind(owner.to_string()).bind(service.to_string()).bind(permission.as_str()).execute(&mut *tx).await?
        };
        if result.rows_affected() != 0 {
            sqlx::query("INSERT INTO permission_audit(owner,workspace_id,service_id,action,permission,timestamp_ms) VALUES (?,?,?,?,?,?)")
                .bind(owner.to_string()).bind(workspace.to_string()).bind(service.to_string()).bind(if enabled {"grant_added"} else {"grant_revoked"}).bind(permission.as_str()).bind(now).execute(&mut *tx).await?;
            if !enabled && permission == Permission::Execute {
                // This is interruption intent, not proof that a native process stopped.
                sqlx::query("UPDATE tasks SET cancel_reason=COALESCE(cancel_reason,'user') WHERE owner=? AND service_id=? AND session_id IN (SELECT id FROM session_mappings WHERE workspace_id=?) AND state IN ('dispatching','running','waiting_for_approval','reconciling','outcome_unknown')")
                    .bind(owner.to_string()).bind(service.to_string()).bind(workspace.to_string()).execute(&mut *tx).await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }
    pub async fn check_workspace_grant(
        &self,
        owner: PrincipalId,
        service: ServiceId,
        workspace: WorkspaceId,
        permission: Permission,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        authorize(&mut tx, owner, service, workspace, permission).await?;
        tx.commit().await?;
        Ok(())
    }
}
