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
#[tokio::main]
async fn main() -> std::process::ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .json()
        .init();
    match Cli::parse().command {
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
