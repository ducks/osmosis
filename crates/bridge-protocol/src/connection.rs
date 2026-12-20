//! Authenticated connection metadata, never a caller-selected registry lookup.
use crate::{ServiceId, WorkspaceId};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetConnectionInfo {}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectionInfo {
    pub workspace_id: WorkspaceId,
    /// Use as recipient for read_messages when can_read is true.
    pub recipient: ServiceId,
    /// Configured outgoing peer; use for send_message when can_send is true.
    pub send_to: Option<ServiceId>,
    /// Credential scope intersected with backend support. Each call rechecks grants.
    pub can_read: bool,
    /// Does not guarantee the destination's grants are still available.
    pub can_send: bool,
    /// This connection has opt-in event subscription support configured.
    /// Does not mean a subscription exists or a hosted callback has been verified.
    pub event_subscriptions_available: bool,
    /// Continuous project synchronization enabled by this connection. Separate
    /// operator-configured local task publication is inspected through updates status.
    pub automatic_project_updates: bool,
    pub native_execution: bool,
}
