use std::process::Command;
#[test]
fn doctor_fails_readiness_and_redacts_process_errors() {
    let output = Command::new(env!("CARGO_BIN_EXE_bridge"))
        .args(["doctor", "--codex", "/not-present/secret-executable"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["ready"], false);
    assert_eq!(value["checks"][0]["status"], "fail");
    assert!(!String::from_utf8_lossy(&output.stdout).contains("secret-executable"));
}
#[test]
fn schema_export_cannot_be_confused_with_live_tool_availability() {
    let output = Command::new(env!("CARGO_BIN_EXE_bridge"))
        .arg("schema")
        .output()
        .unwrap();
    assert!(output.status.success());
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["operational"], false);
    assert_eq!(value["tools"].as_array().unwrap().len(), 14);
}

#[test]
fn native_probe_requires_an_explicit_workspace() {
    let output = Command::new(env!("CARGO_BIN_EXE_bridge"))
        .args(["doctor", "--native"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("--workspace"));
}
