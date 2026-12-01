//! Internal persistence; callers still need workspace grants before importing native sessions.
pub mod tasks;

use bridge_protocol::*;
use sqlx::{
    Row, SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("Database operation failed")]
    Database(#[from] sqlx::Error),
    #[error("Migration failed")]
    Migration(#[from] sqlx::migrate::MigrateError),
    #[error("Stored document is invalid")]
    Encoding(#[from] serde_json::Error),
    #[error("Resource is not accessible")]
    Denied,
    #[error(transparent)]
    Task(#[from] BridgeError),
}
pub struct Store {
    pool: SqlitePool,
}
impl Store {
    /// Parent directory must already be private and authorized by the local operator.
    pub async fn open(path: &Path) -> Result<Self, StoreError> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .foreign_keys(true)
            .busy_timeout(std::time::Duration::from_secs(5));
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await?;
        sqlx::migrate!().run(&pool).await?;
        Ok(Self { pool })
    }
    pub async fn close(self) {
        self.pool.close().await;
    }
    pub async fn register(
        &self,
        principal: PrincipalId,
        service: &Service,
    ) -> Result<(), StoreError> {
        if service.owner != principal {
            return Err(StoreError::Denied);
        }
        sqlx::query("INSERT INTO services(id, owner, document) VALUES (?, ?, ?)")
            .bind(service.id.to_string())
            .bind(principal.to_string())
            .bind(serde_json::to_string(service)?)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn service(
        &self,
        principal: PrincipalId,
        id: ServiceId,
    ) -> Result<Option<Service>, StoreError> {
        let document: Option<String> =
            sqlx::query_scalar("SELECT document FROM services WHERE id = ? AND owner = ?")
                .bind(id.to_string())
                .bind(principal.to_string())
                .fetch_optional(&self.pool)
                .await?;
        document
            .map(|s| serde_json::from_str(&s))
            .transpose()
            .map_err(Into::into)
    }
    pub async fn map_session(
        &self,
        principal: PrincipalId,
        session: &Session,
        native_id: &str,
    ) -> Result<(), StoreError> {
        if native_id.is_empty() || native_id.len() > 256 {
            return Err(StoreError::Denied);
        }
        // Conditional insertion enforces service ownership atomically, not via a check/use pair.
        let result = sqlx::query("INSERT INTO session_mappings(id, service_id, owner, workspace_id, native_id) SELECT ?, id, owner, ?, ? FROM services WHERE id = ? AND owner = ?")
            .bind(session.id.to_string()).bind(session.workspace_id.to_string()).bind(native_id).bind(session.service_id.to_string()).bind(principal.to_string()).execute(&self.pool).await?;
        if result.rows_affected() != 1 {
            return Err(StoreError::Denied);
        }
        Ok(())
    }
    pub async fn native_session(
        &self,
        principal: PrincipalId,
        id: SessionId,
    ) -> Result<Option<String>, StoreError> {
        let row = sqlx::query("SELECT native_id FROM session_mappings WHERE id = ? AND owner = ?")
            .bind(id.to_string())
            .bind(principal.to_string())
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(|r| r.get("native_id")))
    }
}
