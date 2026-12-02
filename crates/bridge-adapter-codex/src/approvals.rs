//! Native approval codec. The result is data; it is not permission to execute.
use bridge_protocol::{ApprovalDecision, ApprovalKind, BridgeError, ErrorCode};
use serde_json::{Value, json};

pub struct NativeApproval {
    pub request_key: String,
    pub thread_id: String,
    pub turn_id: String,
    pub item_id: String,
    pub kind: ApprovalKind,
    pub preview: String,
    pub allowed: Vec<ApprovalDecision>,
}
fn invalid() -> BridgeError {
    BridgeError::new(
        ErrorCode::UnsupportedOperation,
        "Native approval shape is not supported",
    )
}
fn field(params: &Value, name: &str) -> Result<String, BridgeError> {
    let s = params
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(invalid)?;
    if s.is_empty() || s.len() > 256 || s.chars().any(char::is_control) {
        return Err(invalid());
    }
    Ok(s.into())
}
pub fn parse(method: &str, id: &Value, params: &Value) -> Result<NativeApproval, BridgeError> {
    if !(id.is_string() || id.is_i64() || id.is_u64()) {
        return Err(invalid());
    }
    let request_key = serde_json::to_string(id).map_err(|_| invalid())?;
    if request_key.len() > 512 {
        return Err(invalid());
    }
    let kind = match method {
        "item/commandExecution/requestApproval" => match params
            .get("kind")
            .map(|v| v.as_str().ok_or_else(invalid))
            .transpose()?
            .unwrap_or("command")
        {
            "command" | "writeStdin" => ApprovalKind::Command,
            "humanCommand" => ApprovalKind::HumanCheckpoint,
            _ => return Err(invalid()),
        },
        "item/fileChange/requestApproval" => ApprovalKind::FileChange,
        _ => return Err(invalid()),
    };
    // Retain every native field for local human inspection, including permissions
    // and amendments. No model-produced summary is used as the approval payload.
    let preview = serde_json::to_string_pretty(params).map_err(|_| invalid())?;
    if preview.len() > 64 * 1024 {
        return Err(invalid());
    }
    let mut allowed = vec![
        ApprovalDecision::AcceptOnce,
        ApprovalDecision::Decline,
        ApprovalDecision::Cancel,
    ];
    if let Some(decisions) = params.get("availableDecisions").filter(|v| !v.is_null()) {
        let decisions = decisions.as_array().ok_or_else(invalid)?;
        allowed.retain(|d| {
            decisions
                .iter()
                .any(|v| v.as_str() == Some(wire_decision(*d)))
        });
    }
    if allowed.is_empty() {
        return Err(invalid());
    }
    Ok(NativeApproval {
        request_key,
        thread_id: field(params, "threadId")?,
        turn_id: field(params, "turnId")?,
        item_id: field(params, "itemId")?,
        kind,
        preview,
        allowed,
    })
}
fn wire_decision(decision: ApprovalDecision) -> &'static str {
    match decision {
        ApprovalDecision::AcceptOnce => "accept",
        ApprovalDecision::Decline => "decline",
        ApprovalDecision::Cancel => "cancel",
    }
}
pub fn response(
    request: &NativeApproval,
    decision: ApprovalDecision,
) -> Result<Value, BridgeError> {
    if !request.allowed.contains(&decision) {
        return Err(invalid());
    }
    let id: Value = serde_json::from_str(&request.request_key).map_err(|_| invalid())?;
    Ok(json!({"id":id,"result":{"decision":wire_decision(decision)}}))
}
pub fn deny_unhandled(method: &str, id: Value) -> Value {
    match method {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            json!({"id":id,"result":{"decision":"cancel"}})
        }
        "item/permissions/requestApproval" => {
            json!({"id":id,"result":{"permissions":{},"scope":"turn"}})
        }
        "mcpServer/elicitation/request" => {
            json!({"id":id,"result":{"action":"cancel","content":null}})
        }
        _ => json!({"id":id,"error":{"code":-32601,"message":"Unsupported native request"}}),
    }
}
