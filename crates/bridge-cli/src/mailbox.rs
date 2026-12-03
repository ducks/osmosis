use bridge_protocol::{CredentialId, PrincipalId};
use bridge_store::{Store, credentials::CredentialScope, messages::MailboxLimits};
use clap::Subcommand;
use serde::Deserialize;
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Subcommand)]
pub enum CredentialCommand {
    /// Issue from an operator-owned scope JSON file; write secret to a new private file.
    Issue {
        #[arg(long)]
        state: PathBuf,
        #[arg(long)]
        scope: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
    Revoke {
        #[arg(long)]
        state: PathBuf,
        #[arg(long)]
        principal: String,
        #[arg(long)]
        id: String,
    },
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ServeConfig {
    state: PathBuf,
    credential_file: PathBuf,
    #[serde(default = "default_quota")]
    max_mailbox_messages: u32,
}
fn default_quota() -> u32 {
    1000
}
fn json_file<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, &'static str> {
    let file = std::fs::File::open(path).map_err(|_| "Cannot open configuration")?;
    if !file
        .metadata()
        .map_err(|_| "Cannot inspect configuration")?
        .is_file()
    {
        return Err("Configuration must be a regular file");
    }
    let mut bytes = Vec::new();
    file.take(16385)
        .read_to_end(&mut bytes)
        .map_err(|_| "Cannot read configuration")?;
    if bytes.len() > 16384 {
        return Err("Configuration exceeds size limit");
    }
    serde_json::from_slice(&bytes).map_err(|_| "Invalid configuration")
}
async fn existing_store(path: &Path) -> Result<Store, &'static str> {
    if !path.is_file() {
        return Err("Existing private state database required");
    }
    Store::open(path)
        .await
        .map_err(|_| "Cannot open private state database")
}
#[cfg(unix)]
fn read_secret(path: &Path) -> Result<String, &'static str> {
    use std::os::unix::{fs::MetadataExt, fs::OpenOptionsExt};
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(
            rustix::fs::OFlags::NOFOLLOW.bits() as i32 | rustix::fs::OFlags::NONBLOCK.bits() as i32,
        )
        .open(path)
        .map_err(|_| "Cannot open credential file")?;
    let metadata = file
        .metadata()
        .map_err(|_| "Cannot inspect credential file")?;
    if !metadata.is_file()
        || metadata.nlink() != 1
        || metadata.mode() & 0o077 != 0
        || metadata.len() > 128
    {
        return Err("Credential file must be private, regular and have no extra links");
    }
    let mut text = String::new();
    file.take(129)
        .read_to_string(&mut text)
        .map_err(|_| "Cannot read credential file")?;
    if text.len() > 128 {
        return Err("Invalid credential file");
    }
    Ok(text.trim().to_owned())
}
#[cfg(not(unix))]
fn read_secret(_path: &Path) -> Result<String, &'static str> {
    Err("Private credential files are not implemented on this platform")
}
#[cfg(unix)]
fn create_secret(path: &Path) -> Result<std::fs::File, &'static str> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|_| "Credential output must be a new private file")
}
#[cfg(not(unix))]
fn create_secret(_path: &Path) -> Result<std::fs::File, &'static str> {
    Err("Private credential files are not implemented on this platform")
}
pub async fn credentials(command: CredentialCommand) -> Result<(), &'static str> {
    let now = bridge_mcp::mailbox::now_ms().map_err(|_| "Clock unavailable")?;
    match command {
        CredentialCommand::Issue { state, scope, out } => {
            let scope: CredentialScope = json_file(&scope)?;
            let store = existing_store(&state).await?;
            let mut file = create_secret(&out)?;
            let issued = match store.issue_mailbox_credential(&scope, now).await {
                Ok(value) => value,
                Err(_) => {
                    drop(file);
                    let _ = std::fs::remove_file(&out);
                    return Err("Credential scope is not authorized or invalid");
                }
            };
            if file
                .write_all(issued.secret().as_bytes())
                .and_then(|()| file.sync_all())
                .is_err()
            {
                let _ = store
                    .revoke_mailbox_credential(scope.owner, issued.id, now)
                    .await;
                drop(file);
                let _ = std::fs::remove_file(&out);
                return Err("Cannot persist credential file; credential revocation attempted");
            }
            println!(
                "{}",
                serde_json::json!({"credential_id":issued.id,"expires_ms":scope.expires_ms})
            );
            store.close().await;
        }
        CredentialCommand::Revoke {
            state,
            principal,
            id,
        } => {
            let owner: PrincipalId = serde_json::from_value(serde_json::json!(principal))
                .map_err(|_| "Invalid principal ID")?;
            let id: CredentialId = serde_json::from_value(serde_json::json!(id))
                .map_err(|_| "Invalid credential ID")?;
            let store = existing_store(&state).await?;
            store
                .revoke_mailbox_credential(owner, id, now)
                .await
                .map_err(|_| "Credential not accessible")?;
            store.close().await;
            println!("{}", serde_json::json!({"credential_id":id,"revoked":true}));
        }
    }
    Ok(())
}
pub async fn serve(config_path: &Path) -> Result<(), &'static str> {
    let mut config: ServeConfig = json_file(config_path)?;
    let base = config_path.parent().unwrap_or_else(|| Path::new("."));
    if config.state.is_relative() {
        config.state = base.join(config.state);
    }
    if config.credential_file.is_relative() {
        config.credential_file = base.join(config.credential_file);
    }
    let token = read_secret(&config.credential_file)?;
    let store = Arc::new(existing_store(&config.state).await?);
    let server = bridge_mcp::mailbox::MailboxServer::new(
        store,
        token,
        MailboxLimits {
            max_messages: config.max_mailbox_messages,
        },
    )
    .await
    .map_err(|_| "Credential or mailbox configuration unavailable")?;
    bridge_mcp::mailbox::serve_io(server, tokio::io::stdin(), tokio::io::stdout())
        .await
        .map_err(|_| "Mailbox MCP connection failed")
}
pub fn report(result: Result<(), &'static str>) -> std::process::ExitCode {
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{}", serde_json::json!({"error":message}));
            std::process::ExitCode::FAILURE
        }
    }
}
