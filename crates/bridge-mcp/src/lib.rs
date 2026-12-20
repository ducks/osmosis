//! Planned full catalog and a credential-scoped local mailbox MCP server.
pub mod http;
pub mod mailbox;
use bridge_protocol::{connection::*, requests::*, *};
use rmcp::model::{Tool, ToolAnnotations};
use schemars::{JsonSchema, schema_for};

fn tool<I: JsonSchema, O: JsonSchema>(
    name: &'static str,
    description: &'static str,
    read_only: bool,
) -> Tool {
    let input = schema_for!(I)
        .to_value()
        .as_object()
        .expect("struct schema")
        .clone();
    let output = schema_for!(O)
        .to_value()
        .as_object()
        .expect("output schema")
        .clone();
    let mut tool = Tool::new(name, description, input);
    tool.output_schema = Some(output.into());
    tool.annotations = Some(ToolAnnotations::new().read_only(read_only));
    tool
}
pub fn planned_tools() -> Vec<Tool> {
    vec![
        tool::<ListAgents, Page<Service>>("list_agents", "List authorized agent services", true),
        tool::<GetAgentCapabilities, Capabilities>(
            "get_agent_capabilities",
            "Inspect supported operations and constraints",
            true,
        ),
        tool::<ListSessions, Page<Session>>(
            "list_sessions",
            "Discover authorized sessions with coverage information",
            true,
        ),
        tool::<GetSession, Session>("get_session", "Read authorized session metadata", true),
        tool::<CreateSession, Session>(
            "create_session",
            "Create a session in a configured workspace",
            false,
        ),
        tool::<DelegateTask, TaskReceipt>(
            "delegate_task",
            "Submit an authorized context handoff and return a durable task ID",
            false,
        ),
        tool::<ResumeSession, TaskReceipt>(
            "resume_session",
            "Submit follow-up instructions to the same session",
            false,
        ),
        tool::<GetTaskStatus, TaskStatus>(
            "get_task_status",
            "Read task state without waiting for completion",
            true,
        ),
        tool::<GetTaskResult, TaskResult>(
            "get_task_result",
            "Retrieve a result or its current nonterminal state",
            true,
        ),
        tool::<CancelTask, CancelReceipt>(
            "cancel_task",
            "Request interruption; does not roll back side effects",
            false,
        ),
        tool::<SendMessage, Message>(
            "send_message",
            "Store a message; never grants permissions or starts execution",
            false,
        ),
        tool::<ReadMessages, Page<Message>>(
            "read_messages",
            "Read an authorized mailbox without acknowledging human review",
            true,
        ),
        tool::<ListArtifacts, Page<Artifact>>(
            "list_artifacts",
            "List authorized task artifact metadata",
            true,
        ),
        tool::<GetConnectionInfo, ConnectionInfo>(
            "get_connection_info",
            "Discover this authenticated connection’s workspace, inbox recipient and outgoing peer. Call before reading or sending messages when IDs are unknown. Does not grant permissions or execute tasks.",
            true,
        ),
        tool::<GetArtifact, ArtifactChunk>(
            "get_artifact",
            "Retrieve a bounded artifact chunk by ID, never by path",
            true,
        ),
    ]
}

pub mod events;
