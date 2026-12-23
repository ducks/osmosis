//! Atomic, operator-only mailbox provisioning. No execution or artifact grants.
use crate::{SqliteStore, StoreError};
use bridge_core::workspace::WorkspaceRoot;
use bridge_protocol::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailboxService {
    pub id: ServiceId,
    pub name: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailboxSetup {
    pub owner: PrincipalId,
    pub workspace_id: WorkspaceId,
    pub services: Vec<MailboxService>,
}
impl MailboxSetup {
    pub fn validate(&self) -> Result<(), BridgeError> {
        if self.services.is_empty() || self.services.len() > 32 {
            return Err(BridgeError::invalid("Setup requires 1 to 32 services"));
        }
        let mut ids = BTreeSet::new();
        for service in &self.services {
            if !ids.insert(service.id)
                || service.name.trim().is_empty()
                || service.name.len() > 128
                || service.name.chars().any(char::is_control)
            {
                return Err(BridgeError::invalid("Invalid or duplicate mailbox service"));
            }
        }
        Ok(())
    }
}
impl SqliteStore {
    /// Explicit local operator action: add a NEW mailbox service to an existing
    /// workspace. Never overwrite registration or restore revoked grants.
    pub async fn add_mailbox_recipient(
        &self,
        owner: PrincipalId,
        workspace: WorkspaceId,
        service: &MailboxService,
        now: i64,
    ) -> Result<(), StoreError> {
        MailboxSetup {
            owner,
            workspace_id: workspace,
            services: vec![service.clone()],
        }
        .validate()?;
        if now < 0 {
            return Err(BridgeError::invalid("Invalid timestamp").into());
        }
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let exists: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM workspaces WHERE id=? AND owner=?")
                .bind(workspace.to_string())
                .bind(owner.to_string())
                .fetch_one(&mut *tx)
                .await?;
        if exists != 1 {
            return Err(StoreError::Denied);
        }
        let document = Service {
            id: service.id,
            owner,
            name: service.name.clone(),
            kind: ServiceKind::Service,
            capabilities: Capabilities::default(),
        };
        sqlx::query("INSERT INTO services(id,owner,document) VALUES (?,?,?)")
            .bind(service.id.to_string())
            .bind(owner.to_string())
            .bind(serde_json::to_string(&document)?)
            .execute(&mut *tx)
            .await?;
        for permission in ["read", "message"] {
            sqlx::query("INSERT INTO workspace_grants(workspace_id,owner,service_id,permission) VALUES (?,?,?,?)")
                .bind(workspace.to_string()).bind(owner.to_string()).bind(service.id.to_string()).bind(permission).execute(&mut *tx).await?;
            sqlx::query("INSERT INTO permission_audit(owner,workspace_id,service_id,action,permission,timestamp_ms) VALUES (?,?,?,'grant_added',?,?)")
                .bind(owner.to_string()).bind(workspace.to_string()).bind(service.id.to_string()).bind(permission).bind(now).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }
    /// All IDs and roots must be new. Repeating setup cannot restore revoked grants
    /// or replace an existing service/root. Any conflict rolls back the whole set.
    pub async fn initialize_mailboxes(
        &self,
        setup: &MailboxSetup,
        root: &WorkspaceRoot,
        now: i64,
    ) -> Result<(), StoreError> {
        self.initialize_services(
            setup,
            root,
            now,
            ServiceKind::Service,
            &["read", "message"],
            false,
        )
        .await
    }
    /// Explicit local operator provisioning. Does not authorize remote delegation.
    pub async fn initialize_local_agent(
        &self,
        setup: &MailboxSetup,
        root: &WorkspaceRoot,
        now: i64,
    ) -> Result<(), StoreError> {
        if setup.services.len() != 1 {
            return Err(BridgeError::invalid("Local setup requires one service").into());
        }
        self.initialize_services(
            setup,
            root,
            now,
            ServiceKind::Agent,
            &["read", "execute"],
            false,
        )
        .await
    }
    /// Register a NEW local agent in an existing, identity-checked workspace.
    /// Existing service IDs conflict; no existing grants are restored.
    pub async fn initialize_local_agent_in_workspace(
        &self,
        setup: &MailboxSetup,
        root: &WorkspaceRoot,
        now: i64,
    ) -> Result<(), StoreError> {
        if setup.services.len() != 1 {
            return Err(BridgeError::invalid("Local setup requires one service").into());
        }
        self.initialize_services(
            setup,
            root,
            now,
            ServiceKind::Agent,
            &["read", "execute"],
            true,
        )
        .await
    }
    async fn initialize_services(
        &self,
        setup: &MailboxSetup,
        root: &WorkspaceRoot,
        now: i64,
        kind: ServiceKind,
        permissions: &[&str],
        existing_workspace: bool,
    ) -> Result<(), StoreError> {
        setup.validate()?;
        if now < 0 {
            return Err(BridgeError::invalid("Invalid timestamp").into());
        }
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let identity = root.identity();
        if existing_workspace {
            use sqlx::Row;
            let row = sqlx::query(
                "SELECT root_path,root_device,root_inode FROM workspaces WHERE id=? AND owner=?",
            )
            .bind(setup.workspace_id.to_string())
            .bind(setup.owner.to_string())
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(StoreError::Denied)?;
            if row.try_get::<String, _>("root_path")? != identity.path
                || row.try_get::<String, _>("root_device")? != identity.device
                || row.try_get::<String, _>("root_inode")? != identity.inode
            {
                return Err(StoreError::Denied);
            }
        } else {
            sqlx::query(
            "INSERT INTO workspaces(id,owner,root_path,root_device,root_inode) VALUES (?,?,?,?,?)",
        )
        .bind(setup.workspace_id.to_string())
        .bind(setup.owner.to_string())
        .bind(&identity.path)
        .bind(&identity.device)
        .bind(&identity.inode)
        .execute(&mut *tx)
        .await?;
            sqlx::query("INSERT INTO permission_audit(owner,workspace_id,action,timestamp_ms) VALUES (?,?,'workspace_configured',?)")
            .bind(setup.owner.to_string()).bind(setup.workspace_id.to_string()).bind(now).execute(&mut *tx).await?;
        }
        for service in &setup.services {
            let document = Service {
                id: service.id,
                owner: setup.owner,
                name: service.name.clone(),
                kind,
                capabilities: Capabilities::default(),
            };
            sqlx::query("INSERT INTO services(id,owner,document) VALUES (?,?,?)")
                .bind(service.id.to_string())
                .bind(setup.owner.to_string())
                .bind(serde_json::to_string(&document)?)
                .execute(&mut *tx)
                .await?;
            for permission in permissions {
                sqlx::query("INSERT INTO workspace_grants(workspace_id,owner,service_id,permission) VALUES (?,?,?,?)")
                    .bind(setup.workspace_id.to_string()).bind(setup.owner.to_string()).bind(service.id.to_string()).bind(permission).execute(&mut *tx).await?;
                sqlx::query("INSERT INTO permission_audit(owner,workspace_id,service_id,action,permission,timestamp_ms) VALUES (?,?,?,'grant_added',?,?)")
                    .bind(setup.owner.to_string()).bind(setup.workspace_id.to_string()).bind(service.id.to_string()).bind(permission).bind(now).execute(&mut *tx).await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }
}
