//! Immutable, bounded artifact snapshots stored atomically with their metadata.
use crate::{SqliteStore, StoreError, permissions::authorize_session};
use base64::{Engine, engine::general_purpose::STANDARD};
use bridge_core::workspace::{MAX_TASK_ARTIFACT_BYTES, Permission, WorkspaceRoot};
use bridge_protocol::{requests::GetArtifact, *};
use sha2::{Digest, Sha256};
use sqlx::Row;
use std::path::Path;
type Result<T> = std::result::Result<T, StoreError>;
fn parse<T: serde::de::DeserializeOwned>(s: String) -> Result<T> {
    Ok(serde_json::from_value(serde_json::Value::String(s))?)
}
fn metadata(row: &sqlx::sqlite::SqliteRow) -> Result<Artifact> {
    Ok(Artifact {
        id: parse(row.try_get("id")?)?,
        task_id: parse(row.try_get("task_id")?)?,
        name: row.try_get("name")?,
        media_type: row.try_get("media_type")?,
        size: row.try_get::<i64, _>("size")? as u64,
        sha256: row.try_get("sha256")?,
    })
}
impl SqliteStore {
    /// Explicit export requested through an authorized task. File IO is bounded,
    /// but currently synchronous: a future server should call this on a dedicated
    /// blocking worker rather than its async request dispatcher.
    pub async fn capture_artifact(
        &self,
        owner: PrincipalId,
        task: TaskId,
        relative: &Path,
        now: i64,
    ) -> Result<Artifact> {
        self.capture_snapshot(owner, task, relative, now, false)
            .await
    }
    /// Explicit operator capture after success. Snapshot and result references commit together.
    /// This associates bytes with a task; it does not prove the task created those bytes.
    pub async fn capture_completed_artifact(
        &self,
        owner: PrincipalId,
        task: TaskId,
        relative: &Path,
        now: i64,
    ) -> Result<Artifact> {
        self.capture_snapshot(owner, task, relative, now, true)
            .await
    }
    async fn capture_snapshot(
        &self,
        owner: PrincipalId,
        task: TaskId,
        relative: &Path,
        now: i64,
        attach: bool,
    ) -> Result<Artifact> {
        if now < 0 {
            return Err(BridgeError::invalid("Invalid timestamp").into());
        }
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let session: String =
            sqlx::query_scalar("SELECT session_id FROM tasks WHERE id=? AND owner=?")
                .bind(task.to_string())
                .bind(owner.to_string())
                .fetch_optional(&mut *tx)
                .await?
                .ok_or(StoreError::Denied)?;
        let mut result: Option<TaskResult> = if attach {
            let row = sqlx::query("SELECT state,result_json FROM tasks WHERE id=? AND owner=?")
                .bind(task.to_string())
                .bind(owner.to_string())
                .fetch_one(&mut *tx)
                .await?;
            if row.get::<String, _>("state") != "succeeded" {
                return Err(BridgeError::new(
                    ErrorCode::InvalidTransition,
                    "Artifacts can be attached only to successful tasks",
                )
                .into());
            }
            let result: TaskResult = serde_json::from_str(row.try_get("result_json")?)?;
            if !matches!(result, TaskResult::Complete { .. }) {
                return Err(StoreError::Denied);
            }
            Some(result)
        } else {
            None
        };
        let identity =
            authorize_session(&mut tx, owner, parse(session)?, Permission::Artifact).await?;
        let root = WorkspaceRoot::open(Path::new(&identity.path))?;
        if root.identity() != &identity {
            return Err(StoreError::Denied);
        }
        let bytes = root.snapshot(relative)?;
        let name = relative.to_str().ok_or(StoreError::Denied)?;
        if name.len() > 4096 || name.chars().any(char::is_control) {
            return Err(StoreError::Denied);
        }
        let digest = format!("{:x}", Sha256::digest(&bytes));
        if attach
            && let Some(row) = sqlx::query("SELECT id,task_id,name,media_type,size,sha256 FROM artifacts WHERE task_id=? AND owner=? AND name=? AND sha256=? ORDER BY id LIMIT 1")
                .bind(task.to_string()).bind(owner.to_string()).bind(name).bind(&digest).fetch_optional(&mut *tx).await?
        {
            let artifact = metadata(&row)?;
            attach_result(&mut tx, task, result.as_mut(), artifact.id, now).await?;
            tx.commit().await?;
            return Ok(artifact);
        }
        let (total, count): (i64, i64) =
            sqlx::query_as("SELECT COALESCE(SUM(size),0),COUNT(*) FROM artifacts WHERE task_id=?")
                .bind(task.to_string())
                .fetch_one(&mut *tx)
                .await?;
        if total + bytes.len() as i64 > MAX_TASK_ARTIFACT_BYTES || count >= 1000 {
            return Err(BridgeError::invalid("Task artifact quota exceeded").into());
        }
        let artifact = Artifact {
            id: ArtifactId::new(),
            task_id: task,
            name: name.into(),
            media_type: "application/octet-stream".into(),
            size: bytes.len() as u64,
            sha256: digest,
        };
        sqlx::query("INSERT INTO artifacts(id,task_id,owner,name,media_type,size,sha256,bytes) VALUES (?,?,?,?,?,?,?,?)")
            .bind(artifact.id.to_string()).bind(task.to_string()).bind(owner.to_string()).bind(&artifact.name).bind(&artifact.media_type).bind(artifact.size as i64).bind(&artifact.sha256).bind(bytes).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO audit_events(task_id,owner,action,state,timestamp_ms) SELECT id,owner,'artifact_captured',state,? FROM tasks WHERE id=?")
            .bind(now).bind(task.to_string()).execute(&mut *tx).await?;
        attach_result(&mut tx, task, result.as_mut(), artifact.id, now).await?;
        tx.commit().await?;
        Ok(artifact)
    }
    pub async fn get_artifact(
        &self,
        owner: PrincipalId,
        request: &GetArtifact,
        now: i64,
    ) -> Result<ArtifactChunk> {
        request.validate()?;
        if now < 0 {
            return Err(BridgeError::invalid("Invalid timestamp").into());
        }
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let row = sqlx::query("SELECT a.*, t.session_id FROM artifacts a JOIN tasks t ON t.id=a.task_id WHERE a.id=? AND a.owner=?")
            .bind(request.artifact_id.to_string()).bind(owner.to_string()).fetch_optional(&mut *tx).await?.ok_or(StoreError::Denied)?;
        authorize_session(
            &mut tx,
            owner,
            parse(row.try_get("session_id")?)?,
            Permission::Artifact,
        )
        .await?;
        let artifact = metadata(&row)?;
        let bytes: Vec<u8> = row.try_get("bytes")?;
        if bytes.len() as u64 != artifact.size
            || format!("{:x}", Sha256::digest(&bytes)) != artifact.sha256
        {
            return Err(BridgeError::new(
                ErrorCode::InvalidRequest,
                "Artifact integrity check failed",
            )
            .into());
        }
        if request.offset > artifact.size {
            return Err(BridgeError::invalid("Artifact offset exceeds length").into());
        }
        let end = (request.offset + u64::from(request.length)).min(artifact.size);
        let base64 = STANDARD.encode(&bytes[request.offset as usize..end as usize]);
        sqlx::query("INSERT INTO audit_events(task_id,owner,action,state,timestamp_ms) SELECT id,owner,'artifact_read',state,? FROM tasks WHERE id=?")
            .bind(now).bind(artifact.task_id.to_string()).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(ArtifactChunk {
            next_offset: (end < artifact.size).then_some(end),
            artifact,
            offset: request.offset,
            base64,
        })
    }
    pub async fn list_artifacts(
        &self,
        owner: PrincipalId,
        task: TaskId,
        after: Option<ArtifactId>,
        limit: u32,
    ) -> Result<Vec<Artifact>> {
        if limit == 0 || limit > MAX_PAGE_SIZE {
            return Err(BridgeError::invalid("Invalid page size").into());
        }
        let mut tx = self.pool.begin().await?;
        let session: String =
            sqlx::query_scalar("SELECT session_id FROM tasks WHERE id=? AND owner=?")
                .bind(task.to_string())
                .bind(owner.to_string())
                .fetch_optional(&mut *tx)
                .await?
                .ok_or(StoreError::Denied)?;
        authorize_session(&mut tx, owner, parse(session)?, Permission::Artifact).await?;
        let rows = sqlx::query("SELECT id,task_id,name,media_type,size,sha256 FROM artifacts WHERE owner=? AND task_id=? AND id>? ORDER BY id LIMIT ?")
            .bind(owner.to_string()).bind(task.to_string()).bind(after.map(|id|id.to_string()).unwrap_or_default()).bind(limit).fetch_all(&mut *tx).await?;
        let result = rows.iter().map(metadata).collect::<Result<_>>()?;
        tx.commit().await?;
        Ok(result)
    }
}

async fn attach_result(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    task: TaskId,
    result: Option<&mut TaskResult>,
    id: ArtifactId,
    now: i64,
) -> Result<()> {
    if let Some(result) = result {
        let TaskResult::Complete { artifacts, .. } = result else {
            return Err(StoreError::Denied);
        };
        if artifacts.contains(&id) {
            return Ok(());
        }
        artifacts.push(id);
        validate_size(result, 1024 * 1024)?;
        sqlx::query("UPDATE tasks SET result_json=? WHERE id=?")
            .bind(serde_json::to_string(result)?)
            .bind(task.to_string())
            .execute(&mut **tx)
            .await?;
        sqlx::query("INSERT INTO audit_events(task_id,owner,action,state,timestamp_ms) SELECT id,owner,'artifact_attached',state,? FROM tasks WHERE id=?")
            .bind(now).bind(task.to_string()).execute(&mut **tx).await?;
    }
    Ok(())
}
