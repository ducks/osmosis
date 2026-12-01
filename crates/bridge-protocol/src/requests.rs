use crate::*;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Pagination {
    pub cursor: Option<String>,
    pub limit: u32,
}
impl Default for Pagination {
    fn default() -> Self {
        Self {
            cursor: None,
            limit: 50,
        }
    }
}
impl Pagination {
    pub fn validate(&self) -> Result<(), BridgeError> {
        if self.limit == 0
            || self.limit > MAX_PAGE_SIZE
            || self.cursor.as_ref().is_some_and(|s| s.len() > 4096)
        {
            return Err(BridgeError::invalid("Invalid pagination bounds"));
        }
        Ok(())
    }
}
macro_rules! request {
    ($name:ident { $($field:ident: $ty:ty),* $(,)? }) => {
        #[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
        #[serde(deny_unknown_fields)]
        pub struct $name { $(pub $field: $ty),* }
    };
}
request!(ListAgents { page: Pagination });
request!(GetAgentCapabilities {
    agent_id: ServiceId
});
request!(ListSessions {
    agent_id: ServiceId,
    workspace_id: WorkspaceId,
    page: Pagination
});
request!(GetSession {
    session_id: SessionId
});
request!(CreateSession {
    agent_id: ServiceId,
    workspace_id: WorkspaceId,
    idempotency_key: String
});
request!(DelegateTask {
    session_id: SessionId,
    context: ContextBundle,
    idempotency_key: String,
    timeout_seconds: u32
});
request!(ResumeSession {
    session_id: SessionId,
    parent_task_id: TaskId,
    context: ContextBundle,
    idempotency_key: String,
    timeout_seconds: u32
});
request!(GetTaskStatus { task_id: TaskId });
request!(GetTaskResult {
    task_id: TaskId,
    page: Pagination
});
request!(CancelTask { task_id: TaskId });
// Sender, timestamp, delivery status and IDs are assigned from authenticated context.
request!(SendMessage { recipient: ServiceId, correlation_id: CorrelationId, session_id: Option<SessionId>, task_id: Option<TaskId>, parent_message_id: Option<MessageId>, body: MessagePayload, artifacts: Vec<ArtifactId>, idempotency_key: String });
request!(ReadMessages {
    recipient: ServiceId,
    page: Pagination
});
request!(ListArtifacts {
    task_id: TaskId,
    page: Pagination
});
request!(GetArtifact {
    artifact_id: ArtifactId,
    offset: u64,
    length: u32
});

pub fn validate_key(key: &str) -> Result<(), BridgeError> {
    if key.trim().is_empty() || key.len() > 128 {
        return Err(BridgeError::invalid(
            "Idempotency key must contain 1 to 128 bytes",
        ));
    }
    Ok(())
}
impl DelegateTask {
    pub fn validate(&self) -> Result<(), BridgeError> {
        self.context.validate()?;
        validate_key(&self.idempotency_key)?;
        if self.timeout_seconds == 0 || self.timeout_seconds > 86400 {
            return Err(BridgeError::invalid(
                "Timeout must be between 1 and 86400 seconds",
            ));
        }
        Ok(())
    }
}
impl ResumeSession {
    pub fn validate(&self) -> Result<(), BridgeError> {
        DelegateTask {
            session_id: self.session_id,
            context: self.context.clone(),
            idempotency_key: self.idempotency_key.clone(),
            timeout_seconds: self.timeout_seconds,
        }
        .validate()
    }
}
impl SendMessage {
    pub fn validate(&self) -> Result<(), BridgeError> {
        validate_key(&self.idempotency_key)?;
        if let MessagePayload::Task(bundle) = &self.body {
            bundle.validate()?;
        }
        validate_size(self, MAX_MESSAGE_BYTES)
    }
}
impl GetArtifact {
    pub fn validate(&self) -> Result<(), BridgeError> {
        if self.length == 0
            || self.length > MAX_ARTIFACT_CHUNK
            || self.offset.checked_add(u64::from(self.length)).is_none()
        {
            return Err(BridgeError::invalid("Invalid artifact range"));
        }
        Ok(())
    }
}
