mod approvals;
mod artifacts;
mod connect;
mod events;
mod local;
mod mailbox;
mod updates;
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use tracing_subscriber::{Layer, layer::SubscriberExt, util::SubscriberInitExt};

#[derive(Parser)]
#[command(
    name = "bridge",
    version,
    about = "Osmosis local mailbox MCP and operator-controlled native tasks"
)]
struct Cli {
    /// Persistence backend. Unimplemented backends fail without fallback.
    #[arg(long, global = true, default_value = "sqlite")]
    storage: String,
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Configure project subscriptions and publish durable task-result updates.
    Updates {
        #[command(subcommand)]
        command: updates::UpdateCommand,
    },
    /// Report supported operations without opening a database.
    StorageCapabilities,
    /// Configure or inspect an official managed tunnel to the mailbox.
    Connect {
        #[command(subcommand)]
        command: connect::ConnectCommand,
    },
    /// Inspect and remove local event subscriptions.
    Events {
        #[command(subcommand)]
        command: events::EventCommand,
    },
    /// Explicit local artifact grants, snapshots and retrieval.
    Artifacts {
        #[command(subcommand)]
        command: artifacts::ArtifactCommand,
    },
    /// Local operator native execution; never exposed through MCP.
    Local {
        #[command(subcommand)]
        command: local::LocalCommand,
    },
    /// Export planned MCP schemas; these tools are not live handlers.
    Schema,
    /// Provision new mailbox services and read/message grants from operator config.
    Init {
        #[arg(long)]
        config: PathBuf,
    },
    /// Run the mailbox MCP server over stdio or authenticated loopback HTTP.
    Serve {
        #[arg(long, required_unless_present = "http", conflicts_with = "http")]
        stdio: bool,
        #[arg(long)]
        http: bool,
        #[arg(long)]
        config: PathBuf,
    },
    /// Local-operator credential administration. Never exposed as MCP tools.
    Credentials {
        #[command(subcommand)]
        command: mailbox::CredentialCommand,
    },
    /// Inspect local operator-owned mailboxes; not a service credential interface.
    Messages {
        #[command(subcommand)]
        command: MessageCommand,
    },
    /// Review native requests locally; never available through MCP.
    Approvals {
        #[command(subcommand)]
        command: approvals::ReviewCommand,
    },
    /// Probe Codex; optionally inspect app-server in an explicitly selected workspace.
    Doctor {
        /// Validate local mailbox configuration and a real MCP subprocess handshake.
        #[arg(long, conflicts_with_all = ["native", "workspace"])]
        config: Option<PathBuf>,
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
    // The SDK can log raw malformed frames. Suppress dependency logs even when
    // RUST_LOG requests trace; only bridge-owned events reach this subscriber.
    tracing_subscriber::registry()
        .with(tracing_subscriber::EnvFilter::from_default_env())
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(std::io::stderr)
                .json()
                .with_filter(tracing_subscriber::filter::filter_fn(|metadata| {
                    metadata.target().starts_with("bridge")
                })),
        )
        .init();
    let cli = Cli::parse();
    let capabilities = match bridge_store::Store::backend_capabilities(&cli.storage) {
        Ok(capabilities) => capabilities,
        Err(_) => {
            eprintln!(
                "{}",
                serde_json::json!({"error":{
                "code":"unsupported_operation", "message":"Storage backend is not implemented"
            }, "available_backends":["sqlite"]})
            );
            return std::process::ExitCode::FAILURE;
        }
    };
    match cli.command {
        Command::StorageCapabilities => {
            println!(
                "{}",
                serde_json::json!({"backend":cli.storage,"operations":capabilities})
            );
            std::process::ExitCode::SUCCESS
        }
        Command::Updates { command } => mailbox::report(updates::run(command).await),
        Command::Connect { command } => mailbox::report(connect::run(command).await),
        Command::Events { command } => mailbox::report(events::run(command).await),
        Command::Artifacts { command } => mailbox::report(artifacts::run(command).await),
        Command::Local { command } => mailbox::report(local::run(command).await),
        Command::Approvals { command } => mailbox::report(approvals::run(command).await),
        Command::Init { config } => mailbox::report(mailbox::initialize(&config).await),
        Command::Serve { config, http, .. } => mailbox::report(if http {
            mailbox::serve_http(&config).await
        } else {
            mailbox::serve(&config).await
        }),
        Command::Credentials { command } => mailbox::report(mailbox::credentials(command).await),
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
            config,
            codex,
            native,
            workspace,
        } => {
            if let Some(config) = config {
                return mailbox::doctor(&config).await;
            }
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
                    {"name": "authentication", "status": "unknown", "detail": "Local mailbox credentials supported; OAuth is not implemented"},
                    {"name": "connectivity", "status": "unknown", "detail": "Local stdio MCP supported; no HTTP listener implemented"}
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
