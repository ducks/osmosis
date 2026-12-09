//! Host-local runtime exclusion. SQLite transactions alone do not own a native worker.
use crate::{
    SqliteStore, StoreError,
    permissions::{authorize, authorize_session},
};
use bridge_core::workspace::{Permission, RootIdentity, WorkspaceRoot};
use bridge_protocol::*;
use sqlx::Row;

/// Held across recovery, native startup, execution and shutdown. Never unlink the
/// locked database or serialize this guard. Inspectors and enqueuers need no lock.
pub struct RuntimeGuard {
    _resource: Box<dyn Send + Sync>,
}
impl RuntimeGuard {
    /// Own a backend lease until this guard is dropped. The resource must enforce exclusion.
    pub fn from_resource(resource: impl Send + Sync + 'static) -> Self {
        Self {
            _resource: Box::new(resource),
        }
    }
}
impl SqliteStore {
    #[cfg(target_os = "linux")]
    pub fn lock_runtime(&self) -> Result<RuntimeGuard, StoreError> {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(
                rustix::fs::OFlags::NOFOLLOW.bits() as i32
                    | rustix::fs::OFlags::NONBLOCK.bits() as i32,
            )
            .open(&self.path)
            .map_err(|_| StoreError::Denied)?;
        let metadata = file.metadata().map_err(|_| StoreError::Denied)?;
        if !metadata.is_file() || metadata.nlink() != 1 {
            return Err(StoreError::Denied);
        }
        file.try_lock().map_err(|_| {
            BridgeError::new(
                ErrorCode::SessionBusy,
                "Another local runtime owns this state database",
            )
        })?;
        Ok(RuntimeGuard::from_resource(file))
    }
    #[cfg(not(target_os = "linux"))]
    pub fn lock_runtime(&self) -> Result<RuntimeGuard, StoreError> {
        Err(BridgeError::unsupported().into())
    }

    pub async fn validate_local_workspace(
        &self,
        owner: PrincipalId,
        service: ServiceId,
        workspace: WorkspaceId,
        root: &WorkspaceRoot,
    ) -> Result<(), StoreError> {
        let mut tx = self.pool.begin().await?;
        for permission in [Permission::Read, Permission::Execute] {
            authorize(&mut tx, owner, service, workspace, permission).await?;
        }
        let row = sqlx::query(
            "SELECT root_path,root_device,root_inode FROM workspaces WHERE id=? AND owner=?",
        )
        .bind(workspace.to_string())
        .bind(owner.to_string())
        .fetch_one(&mut *tx)
        .await?;
        let stored = RootIdentity {
            path: row.try_get("root_path")?,
            device: row.try_get("root_device")?,
            inode: row.try_get("root_inode")?,
        };
        if &stored != root.identity() {
            return Err(StoreError::Denied);
        }
        tx.commit().await?;
        Ok(())
    }
    pub async fn validate_local_session(
        &self,
        owner: PrincipalId,
        session: SessionId,
        service: ServiceId,
        workspace: WorkspaceId,
        root: &WorkspaceRoot,
    ) -> Result<(), StoreError> {
        let mut tx = self.pool.begin().await?;
        let identity = authorize_session(&mut tx, owner, session, Permission::Execute).await?;
        let exists:i64=sqlx::query_scalar("SELECT COUNT(*) FROM session_mappings WHERE id=? AND owner=? AND service_id=? AND workspace_id=?")
            .bind(session.to_string()).bind(owner.to_string()).bind(service.to_string()).bind(workspace.to_string()).fetch_one(&mut *tx).await?;
        if exists != 1 || &identity != root.identity() {
            return Err(StoreError::Denied);
        }
        tx.commit().await?;
        Ok(())
    }
}
