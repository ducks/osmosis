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
pub(crate) fn json_file<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, &'static str> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32);
    }
    let file = options
        .open(path)
        .map_err(|_| "Cannot open configuration")?;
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
pub(crate) fn read_secret(path: &Path) -> Result<String, &'static str> {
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
        || metadata.len() > 4096
    {
        return Err("Credential file must be private, regular and have no extra links");
    }
    let mut text = String::new();
    file.take(4097)
        .read_to_string(&mut text)
        .map_err(|_| "Cannot read credential file")?;
    if text.len() > 4096 {
        return Err("Invalid credential file");
    }
    Ok(text.trim().to_owned())
}
#[cfg(not(unix))]
pub(crate) fn read_secret(_path: &Path) -> Result<String, &'static str> {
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InitConfig {
    state: PathBuf,
    workspace_root: PathBuf,
    mailboxes: bridge_store::setup::MailboxSetup,
}
pub(crate) fn resolve(base: &Path, path: PathBuf) -> PathBuf {
    if path.is_relative() {
        base.join(path)
    } else {
        path
    }
}
pub async fn initialize(config_path: &Path) -> Result<(), &'static str> {
    use bridge_core::workspace::WorkspaceRoot;
    let config: InitConfig = json_file(config_path)?;
    config
        .mailboxes
        .validate()
        .map_err(|_| "Invalid mailbox setup")?;
    let base = config_path.parent().unwrap_or_else(|| Path::new("."));
    let root = WorkspaceRoot::open(&resolve(base, config.workspace_root))
        .map_err(|_| "Cannot open workspace root")?;
    let state = resolve(base, config.state);
    let parent = state
        .parent()
        .ok_or("State file requires a parent directory")?;
    if !parent.exists() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)
                .map_err(|_| "Cannot create private state directory")?;
        }
        #[cfg(not(unix))]
        {
            return Err("Private state directory creation is not implemented on this platform");
        }
    }
    let store = Store::open(&state)
        .await
        .map_err(|_| "Cannot open private state database")?;
    let now = bridge_mcp::mailbox::now_ms().map_err(|_| "Clock unavailable")?;
    let result = store
        .initialize_mailboxes(&config.mailboxes, &root, now)
        .await;
    store.close().await;
    result.map_err(|_|"Mailbox setup conflicts with existing resources or could not be stored; no setup grants changed")?;
    println!(
        "{}",
        serde_json::json!({"owner":config.mailboxes.owner,"workspace_id":config.mailboxes.workspace_id,"services":config.mailboxes.services,"permissions":["read","message"],"native_execution":false})
    );
    Ok(())
}

pub(crate) async fn probe_mailbox(config_path: &Path) -> Result<serde_json::Value, &'static str> {
    use bridge_core::workspace::Permission;
    use bridge_store::StorageOperation;
    use rmcp::ServiceExt;
    let config: ServeConfig = json_file(config_path)?;
    if config.max_mailbox_messages == 0 || config.max_mailbox_messages > 100_000 {
        return Err("Invalid mailbox quota");
    }
    let base = config_path.parent().unwrap_or_else(|| Path::new("."));
    let token = read_secret(&resolve(base, config.credential_file))?;
    let store = existing_store(&resolve(base, config.state)).await?;
    let now = bridge_mcp::mailbox::now_ms().map_err(|_| "Clock unavailable")?;
    let scope = store
        .mailbox_credential_scope(&token, now)
        .await
        .map_err(|_| "Credential is expired, revoked or not authorized")?;
    let can_send =
        scope.send_to.is_some() && store.supports(StorageOperation::SendMessageWithCredential);
    let can_read = scope.can_read && store.supports(StorageOperation::ReadMessagesWithCredential);
    let storage_backend = store.backend_name();
    let storage_operations = store.capabilities();
    if let Some(target) = scope.send_to.filter(|_| can_send) {
        for p in [Permission::Read, Permission::Message] {
            store
                .check_workspace_grant(scope.owner, target, scope.workspace_id, p)
                .await
                .map_err(|_| "Destination mailbox grants are unavailable")?;
        }
    }
    store.close().await;
    let executable = std::env::current_exe().map_err(|_| "Cannot locate bridge executable")?;
    let mut child = tokio::process::Command::new(executable)
        .arg("serve")
        .arg("--stdio")
        .arg("--config")
        .arg(config_path)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "Cannot start mailbox MCP probe")?;
    let read = child.stdout.take().ok_or("Missing MCP output")?;
    let write = child.stdin.take().ok_or("Missing MCP input")?;
    let client = ().serve((read, write)).await.map_err(|_| "Mailbox MCP initialization failed")?;
    let result = client
        .list_tools(None)
        .await
        .map_err(|_| "Mailbox tool discovery failed");
    let cleanup = client.cancel().await;
    let status = child
        .wait()
        .await
        .map_err(|_| "Mailbox MCP cleanup failed")?;
    cleanup.map_err(|_| "Mailbox MCP cleanup failed")?;
    if !status.success() {
        return Err("Mailbox MCP exited unsuccessfully");
    }
    let names: std::collections::BTreeSet<String> = result?
        .tools
        .into_iter()
        .map(|t| t.name.into_owned())
        .collect();
    let mut expected = std::collections::BTreeSet::from(["get_connection_info".to_owned()]);
    if can_read {
        expected.insert("read_messages".to_owned());
    }
    if can_send {
        expected.insert("send_message".to_owned());
    }
    if names != expected {
        return Err("Mailbox tool capabilities differ from backend support and credential scope");
    }
    Ok(
        serde_json::json!({"tools":names,"workspace_id":scope.workspace_id,"service_id":scope.service_id,"credential_expires_ms":scope.expires_ms,"max_mailbox_messages":config.max_mailbox_messages,"storage_backend":storage_backend,"storage_operations":storage_operations}),
    )
}
pub async fn doctor(config_path: &Path) -> std::process::ExitCode {
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        probe_mailbox(config_path),
    )
    .await
    .unwrap_or(Err("Mailbox diagnostics timed out"));
    let (ready, detail) = match result {
        Ok(value) => (true, value),
        Err(error) => (false, serde_json::json!({"error":error})),
    };
    println!(
        "{}",
        serde_json::json!({"schema_version":1,"scope":"local_mailbox","ready":ready,"native_execution":false,"remote_chatgpt":false,"checks":detail})
    );
    if ready {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HttpServeConfig {
    state: PathBuf,
    credential_file: PathBuf,
    introspection_secret_file: PathBuf,
    #[serde(default = "default_listen")]
    listen: std::net::SocketAddr,
    http: bridge_mcp::http::HttpConfig,
    #[serde(default = "default_quota")]
    max_mailbox_messages: u32,
}
fn default_listen() -> std::net::SocketAddr {
    std::net::SocketAddr::from(([127, 0, 0, 1], 8787))
}
pub async fn serve_http(config_path: &Path) -> Result<(), &'static str> {
    let config: HttpServeConfig = json_file(config_path)?;
    if !config.listen.ip().is_loopback() {
        return Err(
            "HTTP listener must bind to loopback; use an authenticated tunnel or HTTPS proxy",
        );
    }
    let base = config_path.parent().unwrap_or_else(|| Path::new("."));
    let token = read_secret(&base.join(config.credential_file))?;
    let secret = read_secret(&base.join(config.introspection_secret_file))?;
    let store = Arc::new(existing_store(&base.join(config.state)).await?);
    let server = bridge_mcp::mailbox::MailboxServer::new(
        store,
        token,
        MailboxLimits {
            max_messages: config.max_mailbox_messages,
        },
    )
    .await
    .map_err(|_| "Credential or mailbox configuration unavailable")?;
    let (router, events) = bridge_mcp::http::router(config.http, server, secret)?;
    let listener = tokio::net::TcpListener::bind(config.listen)
        .await
        .map_err(|_| "Cannot bind loopback HTTP listener")?;
    tracing::info!(address = %config.listen, "Authenticated mailbox HTTP listener ready");
    let worker = async {
        if let Some(events) = events {
            events.run().await;
        }
        std::future::pending::<()>().await;
    };
    tokio::select! {
        result = axum::serve(listener,router) => result.map_err(|_| "HTTP listener failed"),
        () = worker => Err("Event worker stopped"),
    }
}
