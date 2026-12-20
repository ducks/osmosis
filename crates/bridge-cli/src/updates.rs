//! Local project routing and publication. Never exposed through MCP.
use bridge_protocol::{PrincipalId, ServiceId, WorkspaceId};
use bridge_store::{Store, messages::MailboxLimits, project_updates::ProjectSubscription};
use clap::Subcommand;
use serde::Deserialize;
use std::path::{Path, PathBuf};

fn default_quota() -> u32 {
    1000
}
fn default_batch() -> u32 {
    100
}
fn default_poll() -> u64 {
    1000
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublicationConfig {
    #[serde(default = "default_quota")]
    max_mailbox_messages: u32,
    #[serde(default = "default_batch")]
    batch_size: u32,
}
impl Default for PublicationConfig {
    fn default() -> Self {
        Self {
            max_mailbox_messages: default_quota(),
            batch_size: default_batch(),
        }
    }
}
impl PublicationConfig {
    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        if self.max_mailbox_messages == 0
            || self.max_mailbox_messages > 100_000
            || self.batch_size == 0
            || self.batch_size > 1000
        {
            return Err("Invalid publication bounds");
        }
        Ok(())
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    state: PathBuf,
    owner: PrincipalId,
    subscription: ProjectSubscription,
    #[serde(default)]
    publication: PublicationConfig,
    #[serde(default = "default_poll")]
    poll_ms: u64,
}

#[derive(Subcommand)]
pub enum UpdateCommand {
    /// Explicitly create a NEW destination mailbox with read/message grants in the existing workspace.
    ProvisionRecipient {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        name: String,
    },
    /// Register immutable opt-in routing for future terminal tasks; grants must already exist.
    Configure {
        #[arg(long)]
        config: PathBuf,
    },
    /// Permanently disable routing and stop its pending updates. Existing messages remain.
    Disable {
        #[arg(long)]
        config: PathBuf,
    },
    /// Inspect backlog and delivery records without task result bodies.
    Status {
        #[arg(long)]
        config: PathBuf,
        #[arg(long, default_value_t = 0)]
        cursor: i64,
        #[arg(long, default_value_t = 50)]
        limit: u32,
    },
    /// Publish a bounded batch for this owner/workspace/source; optionally keep polling.
    Run {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        watch: bool,
    },
}

/// Bounded synchronous mailbox publication; errors never change native task state.
pub async fn publish_batch(
    store: &Store,
    owner: PrincipalId,
    workspace: WorkspaceId,
    source: ServiceId,
    config: PublicationConfig,
) -> Result<u32, &'static str> {
    config.validate()?;
    let mut processed = 0;
    for _ in 0..config.batch_size {
        let now = bridge_mcp::mailbox::now_ms().map_err(|_| "Clock unavailable")?;
        let Some(update) = store
            .publish_project_update(
                owner,
                workspace,
                source,
                now,
                MailboxLimits {
                    max_messages: config.max_mailbox_messages,
                },
            )
            .await
            .map_err(|_| "Project publication unavailable; pending records retained")?
        else {
            break;
        };
        // Preserve the local task command's stdout receipt/result contract.
        eprintln!("{}", serde_json::json!({"project_update": update}));
        processed += 1;
    }
    Ok(processed)
}
pub async fn run(command: UpdateCommand) -> Result<(), &'static str> {
    let path: &Path = match &command {
        UpdateCommand::ProvisionRecipient { config, .. }
        | UpdateCommand::Configure { config }
        | UpdateCommand::Disable { config }
        | UpdateCommand::Status { config, .. }
        | UpdateCommand::Run { config, .. } => config,
    };
    let mut config: Config = crate::mailbox::json_file(path)?;
    config
        .subscription
        .validate()
        .map_err(|_| "Invalid subscription configuration")?;
    config.publication.validate()?;
    if !(100..=60_000).contains(&config.poll_ms) {
        return Err("Invalid publication polling interval");
    }
    config.state = crate::mailbox::resolve(
        path.parent().unwrap_or_else(|| Path::new(".")),
        config.state,
    );
    if !config.state.is_file() {
        return Err("Existing private state required");
    }
    let store = Store::open(&config.state)
        .await
        .map_err(|_| "Cannot open private state")?;
    let owner = config.owner;
    let route = &config.subscription;
    let now = bridge_mcp::mailbox::now_ms().map_err(|_| "Clock unavailable")?;
    let value = match command {
        UpdateCommand::ProvisionRecipient { name, .. } => {
            store.add_mailbox_recipient(owner, route.workspace_id, &bridge_store::setup::MailboxService {id:route.recipient,name},now).await.map_err(|_| "Cannot provision new recipient; existing services are never overwritten or reauthorized")?;
            serde_json::json!({"recipient":route.recipient,"workspace_id":route.workspace_id,"permissions":["read","message"]})
        }
        UpdateCommand::Configure { .. } => {
            serde_json::json!({"id":route.id,"enabled":store.configure_project_subscription(owner,route,now).await.map_err(|_| "Cannot configure routing; check grants, identity conflicts and subscription bounds")?})
        }
        UpdateCommand::Disable { .. } => {
            serde_json::json!({"disabled":store.disable_project_subscription(owner,&route.id,now).await.map_err(|_| "Cannot disable subscription")?})
        }
        UpdateCommand::Status { cursor, limit, .. } => serde_json::to_value(
            store
                .project_updates(owner, &route.id, cursor, limit)
                .await
                .map_err(|_| "Cannot inspect subscription or invalid pagination")?,
        )
        .map_err(|_| "Cannot encode status")?,
        UpdateCommand::Run { watch, .. } => {
            // Never implicitly provision routing from a worker invocation.
            store
                .project_updates(owner, &route.id, 0, 1)
                .await
                .map_err(|_| "Configure subscription before running its publisher")?;
            loop {
                let processed = publish_batch(
                    &store,
                    owner,
                    route.workspace_id,
                    route.source_service,
                    config.publication,
                )
                .await?;
                if !watch {
                    break serde_json::json!({"processed":processed,"delivery":"local_mailbox","hosted_notification_verified":false});
                }
                tokio::time::sleep(std::time::Duration::from_millis(config.poll_ms)).await;
            }
        }
    };
    println!("{value}");
    store.close().await;
    Ok(())
}
