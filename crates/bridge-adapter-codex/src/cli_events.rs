//! Reduced evidence for the explicit native mailbox demo, not a task worker.
//! Never treat arbitrary model text or nested tool output as native events.
use bridge_protocol::{BridgeError, ErrorCode};
use serde::Serialize;
use serde_json::Value;
#[derive(Debug, Default, Serialize)]
pub struct MailboxEvidence {
    pub thread_id: Option<String>,
    pub completed: bool,
    pub failed: bool,
    pub read_calls: u32,
    pub send_calls: u32,
    pub other_actions: u32,
    pub failed_calls: u32,
    pub approval_blocked: bool,
}
impl MailboxEvidence {
    pub fn from_jsonl(bytes: &[u8], server: &str) -> Result<Self, BridgeError> {
        let mut evidence = Self::default();
        for line in bytes.split(|b| *b == b'\n').filter(|s| !s.is_empty()) {
            let event: Value = serde_json::from_slice(line).map_err(|_| {
                BridgeError::new(ErrorCode::IncompatibleProtocol, "Invalid native CLI event")
            })?;
            match event["type"].as_str() {
                Some("thread.started") => {
                    let id = event["thread_id"]
                        .as_str()
                        .filter(|s| {
                            !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control)
                        })
                        .ok_or_else(|| BridgeError::invalid("Missing native thread identity"))?;
                    if evidence
                        .thread_id
                        .as_ref()
                        .is_some_and(|previous| previous != id)
                    {
                        return Err(BridgeError::invalid("Multiple native thread identities"));
                    }
                    evidence.thread_id = Some(id.into());
                }
                Some("turn.completed") => evidence.completed = true,
                Some("turn.failed" | "error") => evidence.failed = true,
                Some("item.completed") => {
                    let item = &event["item"];
                    match item["type"].as_str() {
                        Some("agent_message" | "reasoning" | "todo_list") => {}
                        Some("mcp_tool_call") if item["server"] == server => {
                            let tool = item["tool"].as_str();
                            if !matches!(tool, Some("read_messages" | "send_message")) {
                                evidence.other_actions += 1;
                            } else if item["status"] != "completed" || !item["error"].is_null() {
                                evidence.failed_calls += 1;
                                if item["error"]["message"].as_str().is_some_and(|message| {
                                    message.contains("requires approval")
                                        && message.contains("approval policy")
                                }) {
                                    evidence.approval_blocked = true;
                                }
                            } else if tool == Some("read_messages") {
                                evidence.read_calls += 1;
                            } else {
                                evidence.send_calls += 1;
                            }
                        }
                        _ => evidence.other_actions += 1,
                    }
                }
                _ => {}
            }
        }
        Ok(evidence)
    }
    pub fn validates_exchange(&self) -> bool {
        self.thread_id.is_some()
            && self.completed
            && !self.failed
            && self.read_calls > 0
            && self.send_calls > 0
            && self.other_actions == 0
            && self.failed_calls == 0
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn text_and_failed_tools_cannot_substitute_for_completed_mcp_calls() {
        let bytes=br#"{"type":"thread.started","thread_id":"native"}
{"type":"item.completed","item":{"type":"agent_message","text":"I called read_messages and send_message"}}
{"type":"item.completed","item":{"type":"mcp_tool_call","server":"osmosis","tool":"send_message","status":"failed","error":{"message":"PRIVATE"}}}
{"type":"turn.completed"}
"#;
        let evidence = MailboxEvidence::from_jsonl(bytes, "osmosis").unwrap();
        assert!(!evidence.validates_exchange());
        assert_eq!(evidence.send_calls, 0);
        assert!(
            !serde_json::to_string(&evidence)
                .unwrap()
                .contains("PRIVATE")
        );
    }
    #[test]
    fn evidence_requires_both_calls_and_no_other_native_actions() {
        let bytes=br#"{"type":"thread.started","thread_id":"native"}
{"type":"item.completed","item":{"type":"mcp_tool_call","server":"osmosis","tool":"read_messages","status":"completed","error":null}}
{"type":"item.completed","item":{"type":"mcp_tool_call","server":"osmosis","tool":"send_message","status":"completed","error":null}}
{"type":"turn.completed"}
"#;
        assert!(
            MailboxEvidence::from_jsonl(bytes, "osmosis")
                .unwrap()
                .validates_exchange()
        );
        let mut extra = bytes.to_vec();
        extra.extend_from_slice(
            b"{\"type\":\"item.completed\",\"item\":{\"type\":\"command_execution\"}}\n",
        );
        assert!(
            !MailboxEvidence::from_jsonl(&extra, "osmosis")
                .unwrap()
                .validates_exchange()
        );
    }
}
