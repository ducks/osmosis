//! Local owner administration. Never expose these commands as MCP tools.
use bridge_protocol::{PrincipalId, ServiceId, WorkspaceId};
use bridge_store::Store;
use clap::{Args, Subcommand};
use std::path::PathBuf;

#[derive(Args)]
pub struct Scope {
    #[arg(long)]
    state: PathBuf,
    /// Local owner scope, not an authentication credential.
    #[arg(long)]
    principal: String,
    #[arg(long)]
    workspace: String,
    #[arg(long)]
    recipient: String,
}
#[derive(Subcommand)]
pub enum EventCommand {
    /// Inspect subscription state without callback URLs, signing secrets or message bodies.
    List {
        #[command(flatten)]
        scope: Scope,
        #[arg(long, default_value_t = 50)]
        limit: u32,
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Remove a local subscription; already transmitted callbacks cannot be recalled.
    Remove {
        #[command(flatten)]
        scope: Scope,
        #[arg(long)]
        id: String,
    },
}
fn decode<T: serde::de::DeserializeOwned>(value: String) -> Result<T, &'static str> {
    serde_json::from_value(serde_json::Value::String(value)).map_err(|_| "Invalid identifier")
}
pub async fn run(command: EventCommand) -> Result<(), &'static str> {
    let (scope, operation) = match command {
        EventCommand::List {
            scope,
            limit,
            cursor,
        } => (scope, Ok((limit, cursor))),
        EventCommand::Remove { scope, id } => (scope, Err(id)),
    };
    let owner: PrincipalId = decode(scope.principal)?;
    let workspace: WorkspaceId = decode(scope.workspace)?;
    let recipient: ServiceId = decode(scope.recipient)?;
    if !scope.state.is_file() {
        return Err("Existing private state required");
    }
    let store = Store::open(&scope.state)
        .await
        .map_err(|_| "Cannot open private state")?;
    let now = bridge_mcp::mailbox::now_ms().map_err(|_| "Clock unavailable")?;
    let result = match operation {
        Ok((limit, cursor)) => serde_json::to_value(
            store
                .list_event_subscriptions(
                    owner,
                    workspace,
                    recipient,
                    cursor.as_deref(),
                    limit,
                    now,
                )
                .await
                .map_err(|_| "Cannot access subscriptions or invalid pagination")?,
        )
        .map_err(|_| "Cannot encode subscriptions")?,
        Err(id) => {
            serde_json::json!({"removed":store.remove_event_subscription_as_operator(owner,workspace,recipient,&id,now).await.map_err(|_|"Cannot remove subscription")?})
        }
    };
    println!("{result}");
    store.close().await;
    Ok(())
}
