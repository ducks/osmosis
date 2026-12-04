//! Explicit host-operator artifact exports. No arbitrary-path MCP interface.
use base64::{Engine, engine::general_purpose::STANDARD};
use bridge_core::workspace::Permission;
use bridge_protocol::{requests::GetArtifact, *};
use bridge_store::Store;
use clap::{Args, Subcommand};
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};
#[derive(Args)]
pub struct Scope {
    #[arg(long)]
    state: PathBuf,
    /// Local ownership scope, not a credential.
    #[arg(long)]
    principal: String,
}
#[derive(Subcommand)]
pub enum ArtifactCommand {
    /// Explicitly grant or revoke artifact access for one registered workspace/service.
    SetPermission {
        #[command(flatten)]
        scope: Scope,
        #[arg(long)]
        workspace: String,
        #[arg(long)]
        service: String,
        #[arg(long,required=true,action=clap::ArgAction::Set)]
        enabled: bool,
    },
    /// Snapshot an explicit workspace-relative file and attach it to a successful task.
    Capture {
        #[command(flatten)]
        scope: Scope,
        #[arg(long)]
        task: String,
        #[arg(long)]
        path: PathBuf,
    },
    /// List stored snapshots; this is not a complete native changed-file inventory.
    List {
        #[command(flatten)]
        scope: Scope,
        #[arg(long)]
        task: String,
        #[arg(long)]
        after: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: u32,
    },
    /// Verify and download an immutable snapshot to a new private file, without overwriting.
    Get {
        #[command(flatten)]
        scope: Scope,
        #[arg(long)]
        id: String,
        #[arg(long)]
        out: PathBuf,
    },
}
fn decode<T: serde::de::DeserializeOwned>(value: &str) -> Result<T, &'static str> {
    serde_json::from_value(serde_json::Value::String(value.into()))
        .map_err(|_| "Invalid identifier")
}
fn now() -> Result<i64, &'static str> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .ok_or("Clock unavailable")
}
fn print(value: &impl serde::Serialize) -> Result<(), &'static str> {
    println!(
        "{}",
        serde_json::to_string(value).map_err(|_| "Cannot encode artifact receipt")?
    );
    Ok(())
}
pub async fn run(command: ArtifactCommand) -> Result<(), &'static str> {
    let scope = match &command {
        ArtifactCommand::SetPermission { scope, .. }
        | ArtifactCommand::Capture { scope, .. }
        | ArtifactCommand::List { scope, .. }
        | ArtifactCommand::Get { scope, .. } => scope,
    };
    if !scope.state.is_file() {
        return Err("Existing private state required");
    }
    let owner: PrincipalId = decode(&scope.principal)?;
    let store = Store::open(&scope.state)
        .await
        .map_err(|_| "Cannot open private state")?;
    match command {
        ArtifactCommand::SetPermission {
            workspace,
            service,
            enabled,
            ..
        } => {
            let workspace: WorkspaceId = decode(&workspace)?;
            let service: ServiceId = decode(&service)?;
            store
                .set_workspace_grant(
                    owner,
                    workspace,
                    service,
                    Permission::Artifact,
                    enabled,
                    now()?,
                )
                .await
                .map_err(|_| "Cannot change artifact grant for this owner/workspace/service")?;
            print(
                &serde_json::json!({"workspace_id":workspace,"service_id":service,"artifact_access":enabled}),
            )
        }
        ArtifactCommand::Capture { task, path, .. } => {
            let artifact=store.capture_completed_artifact(owner,decode(&task)?,&path,now()?).await.map_err(|_|"Artifact capture denied: check task success, grants, relative path and size")?;
            print(&artifact)
        }
        ArtifactCommand::List {
            task, after, limit, ..
        } => {
            let items = store
                .list_artifacts(
                    owner,
                    decode(&task)?,
                    after.as_deref().map(decode).transpose()?,
                    limit,
                )
                .await
                .map_err(|_| "Artifact listing unavailable")?;
            let next_cursor = if items.len() == limit as usize {
                items.last().map(|a| a.id.to_string())
            } else {
                None
            };
            print(&Page {
                items,
                next_cursor,
                coverage: "Explicitly captured snapshots; not a complete changed-file inventory"
                    .into(),
            })
        }
        ArtifactCommand::Get { id, out, .. } => {
            let id: ArtifactId = decode(&id)?;
            let parent = out
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| std::path::Path::new("."));
            let mut file: Option<tempfile::NamedTempFile> = None;
            let mut expected: Option<Artifact> = None;
            let mut offset = 0;
            let mut digest = Sha256::new();
            loop {
                let chunk = store
                    .get_artifact(
                        owner,
                        &GetArtifact {
                            artifact_id: id,
                            offset,
                            length: MAX_ARTIFACT_CHUNK,
                        },
                        now()?,
                    )
                    .await
                    .map_err(|_| "Artifact access or integrity validation failed")?;
                if chunk.offset != offset || chunk.artifact.id != id {
                    return Err("Invalid artifact chunk identity");
                }
                if let Some(a) = &expected {
                    if a.sha256 != chunk.artifact.sha256
                        || a.size != chunk.artifact.size
                        || a.task_id != chunk.artifact.task_id
                    {
                        return Err("Artifact metadata changed during download");
                    }
                } else {
                    file = Some(
                        tempfile::NamedTempFile::new_in(parent)
                            .map_err(|_| "Cannot create private temporary output")?,
                    );
                    expected = Some(chunk.artifact.clone());
                }
                let bytes = STANDARD
                    .decode(&chunk.base64)
                    .map_err(|_| "Invalid artifact encoding")?;
                let end = offset + bytes.len() as u64;
                if bytes.len() > MAX_ARTIFACT_CHUNK as usize
                    || end > chunk.artifact.size
                    || (chunk.next_offset.is_some()
                        && (bytes.is_empty() || chunk.next_offset != Some(end)))
                {
                    return Err("Invalid artifact chunk bounds");
                }
                file.as_mut()
                    .ok_or("Output unavailable")?
                    .write_all(&bytes)
                    .map_err(|_| "Cannot write artifact output")?;
                digest.update(&bytes);
                if chunk.next_offset.is_none() {
                    if end != chunk.artifact.size
                        || format!("{:x}", digest.finalize()) != chunk.artifact.sha256
                    {
                        return Err("Artifact digest mismatch");
                    }
                    let file = file.take().ok_or("Output unavailable")?;
                    file.as_file()
                        .sync_all()
                        .map_err(|_| "Cannot sync artifact output")?;
                    file.persist_noclobber(&out)
                        .map_err(|_| "Cannot publish artifact; output must not already exist")?;
                    return print(&serde_json::json!({"artifact":chunk.artifact,"saved_to":out}));
                }
                offset = end;
            }
        }
    }
}
