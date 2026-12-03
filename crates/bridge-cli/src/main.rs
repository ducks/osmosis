use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "bridge",
    version,
    about = "Osmosis bridge development tools (execution and serving not yet implemented)"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Export planned MCP schemas; these tools are not live handlers.
    Schema,
    /// Inspect local operator-owned mailboxes; not a service credential interface.
    Messages {
        #[command(subcommand)]
        command: MessageCommand,
    },
    /// Probe Codex; optionally inspect app-server in an explicitly selected workspace.
    Doctor {
        #[arg(long, default_value = "codex")]
        codex: PathBuf,
        /// Start a read-only app-server probe (requires --workspace).
        #[arg(long, requires = "workspace")]
        native: bool,
        #[arg(long, requires = "native")]
        workspace: Option<PathBuf>,
    },
}
#[derive(Subcommand)]
enum MessageCommand {
    /// Read persisted messages without consuming them. Existing private state required.
    List {
        #[arg(long)]
        state: PathBuf,
        /// Local owner scope, not authentication or delegated service identity.
        #[arg(long)]
        principal: String,
        #[arg(long)]
        workspace: String,
        #[arg(long)]
        recipient: String,
        #[arg(long, default_value_t = 50)]
        limit: u32,
        #[arg(long)]
        cursor: Option<String>,
    },
}
#[tokio::main]
async fn main() -> std::process::ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .json()
        .init();
    match Cli::parse().command {
        Command::Messages {
            command:
                MessageCommand::List {
                    state,
                    principal,
                    workspace,
                    recipient,
                    limit,
                    cursor,
                },
        } => match list_messages(state, principal, workspace, recipient, limit, cursor).await {
            Ok(page) => {
                println!(
                    "{}",
                    serde_json::to_string(&page).expect("serializable mailbox")
                );
                std::process::ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("{}", serde_json::json!({"error":error}));
                std::process::ExitCode::FAILURE
            }
        },
        Command::Schema => {
            println!("{}", serde_json::to_string_pretty(&serde_json::json!({ "schema_version": 1, "operational": false, "tools": bridge_mcp::planned_tools() })).expect("serializable catalog"));
            std::process::ExitCode::SUCCESS
        }
        Command::Doctor {
            codex,
            native,
            workspace,
        } => {
            let version = bridge_adapter_codex::probe_version(&codex).await;
            let (status, detail) = match version {
                Ok(v) => ("pass", v),
                Err(e) => ("fail", e.to_string()),
            };
            let native_check = if native {
                match native_probe(
                    &codex,
                    workspace.as_deref().expect("Clap requires workspace"),
                )
                .await
                {
                    Ok(detail) => {
                        serde_json::json!({"name":"native_inspection","status":"pass","detail":detail})
                    }
                    Err(error) => {
                        serde_json::json!({"name":"native_inspection","status":"fail","detail":error.to_string()})
                    }
                }
            } else {
                serde_json::json!({"name":"native_inspection","status":"not_run","detail":"Use --native --workspace PATH for read-only inspection"})
            };
            println!(
                "{}",
                serde_json::json!({"schema_version": 1, "ready": false, "checks": [
                    {"name": "codex_executable", "status": status, "detail": detail},
                    native_check,
                    {"name": "native_execution", "status": "unsupported", "detail": "Native authorization and approval adapter not implemented"},
                    {"name": "authentication", "status": "unknown", "detail": "No authentication configuration implemented"},
                    {"name": "connectivity", "status": "unknown", "detail": "No MCP listener implemented"}
                ]})
            );
            // Readiness must not turn green merely because --version works.
            std::process::ExitCode::FAILURE
        }
    }
}

async fn native_probe(
    executable: &std::path::Path,
    path: &std::path::Path,
) -> Result<serde_json::Value, bridge_protocol::BridgeError> {
    use bridge_adapter_codex::client::NativeProcess;
    use bridge_core::workspace::WorkspaceRoot;
    let root = WorkspaceRoot::open(path)?;
    let mut process = NativeProcess::spawn(executable, &root).await?;
    let result = async {
        let info = process.client.initialize().await?;
        let policy = process.client.policy_assessment(&root).await?;
        let threads = process.client.list_threads(&root, None, 10).await?;
        Ok(serde_json::json!({"server":info,"policy":policy,"visible_threads_first_page":threads.data.len(),"more_threads":threads.next_cursor.is_some(),"execution_tested":false,"authentication_verified":false}))
    }.await;
    let cleanup = process.close().await;
    let value = result?;
    cleanup?;
    Ok(value)
}

async fn list_messages(
    state: PathBuf,
    principal: String,
    workspace: String,
    recipient: String,
    limit: u32,
    cursor: Option<String>,
) -> Result<bridge_protocol::Page<bridge_protocol::Message>, &'static str> {
    let owner =
        serde_json::from_value::<bridge_protocol::PrincipalId>(serde_json::json!(principal))
            .map_err(|_| "Invalid principal ID")?;
    let request: bridge_protocol::requests::ReadMessages = serde_json::from_value(serde_json::json!({"workspace_id":workspace,"recipient":recipient,"page":{"limit":limit,"cursor":cursor}})).map_err(|_| "Invalid mailbox scope")?;
    request.page.validate().map_err(|_| "Invalid pagination")?;
    if !state.is_file() {
        return Err("Existing private state database required");
    }
    let store = bridge_store::Store::open(&state)
        .await
        .map_err(|_| "Cannot open private state database")?;
    let result = store
        .read_messages(owner, &request)
        .await
        .map_err(|_| "Mailbox is not accessible or request is invalid");
    store.close().await;
    result
}
