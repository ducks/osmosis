//! Assessment never upgrades an operator's permissions or native approval policy.
use serde::Serialize;
use serde_json::Value;
#[derive(Debug, Serialize)]
pub struct PolicyAssessment {
    pub execution_permitted: bool,
    pub reasons: Vec<&'static str>,
}
pub fn assess_config(config: &Value) -> PolicyAssessment {
    let mut reasons = Vec::new();
    match config.get("approval_policy").and_then(Value::as_str) {
        Some("untrusted" | "on-request") => {}
        Some("never") => {
            reasons.push("Native approvals are disabled; bridge does not override this setting")
        }
        _ => reasons.push("Native approval policy is unknown or outside the supported contract"),
    }
    if config.get("approvals_reviewer").and_then(Value::as_str) != Some("user") {
        reasons.push("Human approval routing is not explicitly established");
    }
    match config.get("sandbox_mode").and_then(Value::as_str) {
        Some("danger-full-access") => {
            reasons.push("Native sandbox allows unrestricted filesystem access")
        }
        Some("read-only" | "workspace-write") => {
            reasons.push("Legacy sandbox mode does not prove restricted read access")
        }
        _ => reasons.push("Effective native filesystem restrictions are not established"),
    }
    reasons.push(
        "Effective external-tool permissions and human approval transport require validation",
    );
    PolicyAssessment {
        execution_permitted: false,
        reasons,
    }
}
