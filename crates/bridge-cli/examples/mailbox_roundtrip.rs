//! Reproducible local MCP demo, using CLI provisioning and the official SDK.
//! Native model invocation is explicit via --codex; ChatGPT is not invoked.
mod native_mailbox;
use bridge_protocol::{CorrelationId, PrincipalId, ServiceId, WorkspaceId};
use rmcp::{ServiceExt, model::CallToolRequestParams};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
#[derive(clap::Parser)]
struct Args {
    #[arg(long)]
    bridge: PathBuf,
    #[arg(long)]
    config: PathBuf,
    #[arg(long)]
    out: PathBuf,
    /// Explicitly run a native Codex model turn as the recipient.
    #[arg(long, requires = "workspace")]
    codex: Option<PathBuf>,
    /// Authorized native working directory; required only for the Codex trial.
    #[arg(long, requires = "codex")]
    workspace: Option<PathBuf>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    source_name: String,
    recipient_name: String,
    message: String,
    credential_lifetime_seconds: u32,
    max_mailbox_messages: u32,
    #[serde(default = "native_timeout")]
    native_timeout_seconds: u32,
}
fn native_timeout() -> u32 {
    180
}
fn write(path: &Path, value: Value) -> Result<()> {
    std::fs::write(path, serde_json::to_vec_pretty(&value)?)?;
    Ok(())
}
fn run(bridge: &Path, args: &[&str]) -> Result<Value> {
    let output = Command::new(bridge).args(args).output()?;
    if !output.status.success() {
        return Err(
            "Bridge administration command failed; inspect the generated configuration".into(),
        );
    }
    Ok(serde_json::from_slice(&output.stdout)?)
}
async fn connect(
    bridge: &Path,
    config: &Path,
) -> Result<(
    rmcp::service::RunningService<rmcp::RoleClient, ()>,
    tokio::process::Child,
)> {
    let mut child = tokio::process::Command::new(bridge)
        .args(["serve", "--stdio", "--config"])
        .arg(config)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()?;
    let transport = (
        child.stdout.take().ok_or("Missing stdout")?,
        child.stdin.take().ok_or("Missing stdin")?,
    );
    let client =
        tokio::time::timeout(std::time::Duration::from_secs(10), ().serve(transport)).await??;
    Ok((client, child))
}
#[tokio::main]
async fn main() -> Result<()> {
    use clap::Parser;
    let args = Args::parse();
    let bridge = std::fs::canonicalize(&args.bridge)?;
    let mut bytes = Vec::new();
    std::fs::File::open(&args.config)?
        .take(16385)
        .read_to_end(&mut bytes)?;
    if bytes.len() > 16384 {
        return Err("Demo configuration exceeds size limit".into());
    }
    let config: Config = serde_json::from_slice(&bytes)?;
    if config.credential_lifetime_seconds == 0 || config.credential_lifetime_seconds > 86400 {
        return Err("Demo credential lifetime must be 1 to 86400 seconds".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(&args.out)?;
    }
    #[cfg(not(unix))]
    {
        return Err("The demo requires Unix private-file support".into());
    }
    let out = std::fs::canonicalize(&args.out)?;
    let native_root = args
        .workspace
        .as_deref()
        .map(std::fs::canonicalize)
        .transpose()?;
    let workspace_root = if let Some(root) = &native_root {
        root.clone()
    } else {
        std::fs::create_dir(out.join("workspace"))?;
        out.join("workspace")
    };
    let owner = PrincipalId::new();
    let workspace = WorkspaceId::new();
    let source = ServiceId::new();
    let recipient = ServiceId::new();
    write(
        &out.join("setup.json"),
        json!({"state":"state/bridge.sqlite","workspace_root":workspace_root,"mailboxes":{"owner":owner,"workspace_id":workspace,"services":[{"id":source,"name":config.source_name},{"id":recipient,"name":config.recipient_name}]}}),
    )?;
    run(
        &bridge,
        &[
            "init",
            "--config",
            out.join("setup.json").to_str().ok_or("Non-UTF8 path")?,
        ],
    )?;
    let now = bridge_mcp::mailbox::now_ms()?;
    let expiry = now + i64::from(config.credential_lifetime_seconds) * 1000;
    let state = out.join("state/bridge.sqlite");
    let mut reader_credential = None;
    let mut writer_credential = None;
    for (name, service, send_to, can_read) in [
        ("writer", source, Some(recipient), args.codex.is_some()),
        (
            "reader",
            recipient,
            args.codex.as_ref().map(|_| source),
            true,
        ),
    ] {
        let scope = out.join(format!("{name}-scope.json"));
        let secret = out.join(format!("{name}.secret"));
        write(
            &scope,
            json!({"owner":owner,"workspace_id":workspace,"service_id":service,"send_to":send_to,"can_read":can_read,"expires_ms":expiry}),
        )?;
        let receipt = run(
            &bridge,
            &[
                "credentials",
                "issue",
                "--state",
                state.to_str().ok_or("Non-UTF8 path")?,
                "--scope",
                scope.to_str().ok_or("Non-UTF8 path")?,
                "--out",
                secret.to_str().ok_or("Non-UTF8 path")?,
            ],
        )?;
        if name == "reader" {
            reader_credential = Some(receipt["credential_id"].clone());
        } else {
            writer_credential = Some(receipt["credential_id"].clone());
        }
        let serve = out.join(format!("{name}-server.json"));
        write(
            &serve,
            json!({"state":"state/bridge.sqlite","credential_file":format!("{name}.secret"),"max_mailbox_messages":config.max_mailbox_messages}),
        )?;
        let report = run(
            &bridge,
            &["doctor", "--config", serve.to_str().ok_or("Non-UTF8 path")?],
        )?;
        if report["ready"] != true {
            return Err("Mailbox doctor did not report ready".into());
        }
    }
    let (writer, mut writer_process) = connect(&bridge, &out.join("writer-server.json")).await?;
    let marker = format!("mailbox-marker:{}", CorrelationId::new());
    let context_text = if args.codex.is_some() {
        format!(
            "{}\nInclude this marker in your reply: {marker}",
            config.message
        )
    } else {
        config.message
    };
    let request = json!({"workspace_id":workspace,"recipient":recipient,"correlation_id":CorrelationId::new(),"session_id":null,"task_id":null,"parent_message_id":null,"body":{"type":"question","payload":{"text":context_text}},"artifacts":[],"idempotency_key":"demo-message"});
    let result = writer
        .call_tool(
            CallToolRequestParams::new("send_message")
                .with_arguments(request.as_object().ok_or("Invalid request")?.clone()),
        )
        .await?;
    if result.is_error == Some(true) {
        return Err("MCP send failed".into());
    }
    let receipt = result.structured_content.ok_or("Missing message receipt")?;
    writer.cancel().await?;
    if !writer_process.wait().await?.success() {
        return Err("Writer shutdown failed".into());
    }
    if let Some(codex) = args.codex {
        let trial = native_mailbox::Trial {
            bridge: &bridge,
            codex: &codex,
            root: native_root.as_deref().ok_or("Missing workspace")?,
            out: &out,
            state: &state,
            owner,
            workspace,
            source,
            recipient,
            receipt: &receipt,
            marker: &marker,
            writer_credential: writer_credential
                .as_ref()
                .ok_or("Missing writer credential")?,
            reader_credential: reader_credential
                .as_ref()
                .ok_or("Missing reader credential")?,
            timeout_seconds: config.native_timeout_seconds,
        };
        return trial.run().await;
    }
    let writer_credential = writer_credential.ok_or("Missing writer credential receipt")?;
    run(
        &bridge,
        &[
            "credentials",
            "revoke",
            "--state",
            state.to_str().ok_or("Non-UTF8 path")?,
            "--principal",
            &owner.to_string(),
            "--id",
            writer_credential
                .as_str()
                .ok_or("Invalid writer credential receipt")?,
        ],
    )?;
    // Start a separate process after the sender exits: data comes from SQLite.
    let (reader, mut reader_process) = connect(&bridge, &out.join("reader-server.json")).await?;
    let read =
        json!({"workspace_id":workspace,"recipient":recipient,"page":{"limit":10,"cursor":null}});
    let result = reader
        .call_tool(
            CallToolRequestParams::new("read_messages")
                .with_arguments(read.as_object().ok_or("Invalid request")?.clone()),
        )
        .await?;
    let page = result
        .structured_content
        .ok_or("Missing mailbox response")?;
    if result.is_error == Some(true)
        || page["items"][0]["id"] != receipt["id"]
        || page["items"][0]["sender_service"] != source.to_string()
    {
        return Err("Persisted message or attribution did not match".into());
    }
    let credential = reader_credential.ok_or("Missing credential receipt")?;
    run(
        &bridge,
        &[
            "credentials",
            "revoke",
            "--state",
            state.to_str().ok_or("Non-UTF8 path")?,
            "--principal",
            &owner.to_string(),
            "--id",
            credential.as_str().ok_or("Invalid credential receipt")?,
        ],
    )?;
    let denied = reader
        .call_tool(
            CallToolRequestParams::new("read_messages")
                .with_arguments(read.as_object().ok_or("Invalid request")?.clone()),
        )
        .await?;
    if denied.is_error != Some(true) {
        return Err("Revoked live connection unexpectedly retained access".into());
    }
    reader.cancel().await?;
    if !reader_process.wait().await?.success() {
        return Err("Reader shutdown failed".into());
    }
    println!(
        "{}",
        json!({"scope":"local_mailbox","message_id":receipt["id"],"persisted_across_processes":true,"live_revocation_verified":true,"native_execution":false,"chatgpt_invoked":false,"state":state})
    );
    Ok(())
}
