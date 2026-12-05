//! Local connection administration. No remote tool can invoke this module.
use clap::Subcommand;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{io::AsyncReadExt, process::Command};

#[derive(Subcommand)]
pub enum ConnectCommand {
    /// Create/reuse an official tunnel; ChatGPT attachment remains a UI step.
    Chatgpt {
        #[arg(long)]
        config: PathBuf,
        /// Inspect only: never create a tunnel or start/reconfigure its runtime.
        #[arg(long)]
        check: bool,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    tunnel_client: PathBuf,
    bridge_binary: PathBuf,
    mailbox_config: PathBuf,
    runtime_key_file: PathBuf,
    profile_dir: PathBuf,
    alias: String,
    tunnel_id: Option<String>,
    admin_key_file: Option<PathBuf>,
    #[serde(default)]
    organization_ids: Vec<String>,
    #[serde(default)]
    workspace_ids: Vec<String>,
}

fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn resolve(base: &Path, path: &Path) -> Result<PathBuf, &'static str> {
    crate::mailbox::resolve(base, path.to_owned())
        .canonicalize()
        .map_err(|_| "Connection file unavailable")
}

// The tunnel CLI accepts a command string. Deliberately support only unambiguous
// paths until its command parser has a verified portable quoting contract.
fn command_path(path: &Path) -> Result<&str, &'static str> {
    path.to_str()
        .filter(|s| {
            s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b))
        })
        .ok_or("Bridge and mailbox paths must contain only letters, digits, / . _ -")
}

async fn invoke(binary: &Path, args: &[String]) -> Result<Value, &'static str> {
    let mut child = Command::new(binary)
        .args(args)
        .env_remove("OPENAI_ADMIN_KEY")
        .env("LOG_HTTP_RAW_UNSAFE", "false")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "Cannot start connection helper")?;
    let stdout = child
        .stdout
        .take()
        .ok_or("Connection helper output unavailable")?;
    let stderr = child
        .stderr
        .take()
        .ok_or("Connection helper diagnostics unavailable")?;
    let work = async {
        async fn bounded(
            reader: impl tokio::io::AsyncRead + Unpin,
        ) -> Result<Vec<u8>, &'static str> {
            let mut bytes = Vec::new();
            reader
                .take(1_048_577)
                .read_to_end(&mut bytes)
                .await
                .map_err(|_| "Cannot read connection helper result")?;
            if bytes.len() > 1_048_576 {
                return Err("Connection helper output exceeds limit");
            }
            Ok(bytes)
        }
        let (bytes, diagnostics) = tokio::try_join!(bounded(stdout), bounded(stderr))?;
        if !child
            .wait()
            .await
            .map_err(|_| "Cannot wait for connection helper")?
            .success()
        {
            if args.len() == 4
                && args[0] == "runtimes"
                && args[1] == "status"
                && bytes.is_empty()
                && diagnostics
                    == format!(
                        "alias {} is not known; run create or connect first\n",
                        args[2]
                    )
                    .as_bytes()
            {
                return Ok(json!({"alias":args[2],"process_running":false}));
            }
            return Err(
                "Connection helper failed; inspect its local diagnostics (raw output withheld)",
            );
        }
        serde_json::from_slice(&bytes).map_err(|_| "Connection helper returned invalid JSON")
    };
    tokio::time::timeout(Duration::from_secs(60), work)
        .await
        .unwrap_or(Err(
            "Connection helper timed out; inspect the alias before retrying",
        ))
}

fn matches_runtime(status: &Value, config: &Config, command: &str, profile: &str) -> bool {
    let process = &status["process"];
    status["alias"].as_str() == Some(&config.alias)
        && process["target_kind"] == "command"
        && process["target_value"].as_str() == Some(command)
        && process["profile_dir"].as_str() == Some(profile)
        && process["profile_name"].as_str() == Some(&config.alias)
        && config
            .tunnel_id
            .as_ref()
            .is_none_or(|id| process["tunnel_id"].as_str() == Some(id))
}

pub async fn run(command: ConnectCommand) -> Result<(), &'static str> {
    let ConnectCommand::Chatgpt {
        config: file,
        check,
    } = command;
    let file = file
        .canonicalize()
        .map_err(|_| "Connection configuration unavailable")?;
    let base = file
        .parent()
        .ok_or("Connection configuration requires parent")?;
    let config: Config = crate::mailbox::json_file(&file)?;
    if !identifier(&config.alias)
        || config
            .tunnel_id
            .as_ref()
            .is_some_and(|id| !identifier(id) || !id.starts_with("tunnel_"))
        || config
            .organization_ids
            .iter()
            .chain(&config.workspace_ids)
            .any(|id| !identifier(id))
        || config.organization_ids.len() + config.workspace_ids.len() > 32
    {
        return Err("Invalid connection alias or scope identifier");
    }
    if !check
        && config.tunnel_id.is_none()
        && (config.admin_key_file.is_none()
            || config.organization_ids.is_empty() && config.workspace_ids.is_empty())
    {
        return Err(
            "Tunnel creation requires an admin key file and explicit organization/workspace scope",
        );
    }
    let binary = resolve(base, &config.tunnel_client)?;
    let bridge = resolve(base, &config.bridge_binary)?;
    let mailbox = resolve(base, &config.mailbox_config)?;
    let runtime_key = crate::mailbox::resolve(base, config.runtime_key_file.clone());
    if crate::mailbox::read_secret(&runtime_key)?.is_empty() {
        return Err("Runtime key file is empty");
    }
    let profile = crate::mailbox::resolve(base, config.profile_dir.clone());
    let profile_text = profile.to_str().ok_or("Profile directory is not UTF-8")?;
    let mcp_command = format!(
        "{} serve --stdio --config {}",
        command_path(&bridge)?,
        command_path(&mailbox)?
    );
    let mailbox_status = tokio::time::timeout(
        Duration::from_secs(15),
        crate::mailbox::probe_mailbox(&mailbox),
    )
    .await
    .unwrap_or(Err("Mailbox diagnostics timed out"))?;
    let status_args = vec![
        "runtimes".into(),
        "status".into(),
        config.alias.clone(),
        "--json".into(),
    ];
    // Normalize only the exact v0.0.22 missing-alias response.
    // Unknown failures fail closed instead of attempting to recreate resources.
    let before = invoke(&binary, &status_args).await?;
    let running = before["process_running"] == true;
    if running && !matches_runtime(&before, &config, &mcp_command, profile_text) {
        return Err("Running alias differs from requested connection; no changes made");
    }
    if !check && !running {
        let mut args = vec![
            "runtimes".into(),
            "connect".into(),
            "--alias".into(),
            config.alias.clone(),
            "--profile".into(),
            config.alias.clone(),
            "--profile-dir".into(),
            profile_text.into(),
            "--runtime-api-key".into(),
            format!("file:{}", runtime_key.display()),
            "--mcp-command".into(),
            mcp_command.clone(),
            "--json".into(),
        ];
        if let Some(id) = &config.tunnel_id {
            args.extend(["--tunnel-id".into(), id.clone()]);
        } else {
            let admin = crate::mailbox::resolve(
                base,
                config.admin_key_file.clone().ok_or("Admin key required")?,
            );
            if crate::mailbox::read_secret(&admin)?.is_empty() {
                return Err("Admin key file is empty");
            }
            args.extend([
                "--admin-key".into(),
                format!("file:{}", admin.display()),
                "--name".into(),
                config.alias.clone(),
                "--description".into(),
                "Osmosis personal mailbox".into(),
            ]);
            for id in &config.organization_ids {
                args.extend(["--organization-id".into(), id.clone()]);
            }
            for id in &config.workspace_ids {
                args.extend(["--workspace-id".into(), id.clone()]);
            }
        }
        invoke(&binary, &args).await?;
    }
    let status = if check {
        before
    } else {
        invoke(&binary, &status_args).await?
    };
    let ready = status["process_running"] == true
        && status["healthy"] == true
        && status["ready"] == true
        && matches_runtime(&status, &config, &mcp_command, profile_text);
    println!(
        "{}",
        json!({"schema_version":1,"scope":"chatgpt_tunnel","alias":config.alias,
        "runtime_ready":ready,"chatgpt_verified":false,"mailbox":mailbox_status,
        "tunnel_id":status["process"]["tunnel_id"].as_str(),
        "next_step":"Attach this tunnel in https://chatgpt.com/plugins and verify a mailbox round trip"})
    );
    if ready {
        Ok(())
    } else {
        Err(
            "Tunnel not ready or configuration differs; inspect the existing runtime before retrying",
        )
    }
}
