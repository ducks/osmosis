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
    /// Probe the installed Codex version. Does not test login or native execution.
    Doctor {
        #[arg(long, default_value = "codex")]
        codex: PathBuf,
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
        Command::Doctor { codex } => {
            let version = bridge_adapter_codex::probe_version(&codex).await;
            let (status, detail) = match version {
                Ok(v) => ("pass", v),
                Err(e) => ("fail", e.to_string()),
            };
            println!(
                "{}",
                serde_json::json!({"schema_version": 1, "ready": false, "checks": [
                    {"name": "codex_executable", "status": status, "detail": detail},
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
