#![cfg(unix)]
use bridge_protocol::*;
use serde_json::{Value, json};
use std::{
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
    process::{Command, Output},
};
fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bridge"))
        .args(args)
        .output()
        .unwrap()
}
fn write(path: &Path, value: Value) {
    std::fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
}
#[test]
fn fresh_setup_and_scoped_doctor_work_without_internal_provisioning_apis() {
    let temp = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let owner = PrincipalId::new();
    let workspace = WorkspaceId::new();
    let source = ServiceId::new();
    let recipient = ServiceId::new();
    std::fs::create_dir(temp.path().join("workspace")).unwrap();
    let setup = temp.path().join("setup.json");
    let mut configuration = json!({"state":"private/state.sqlite","workspace_root":"workspace","mailboxes":{"owner":owner,"workspace_id":workspace,"services":[{"id":source,"name":"Writer"},{"id":recipient,"name":"Reader"}]}});
    let public = temp.path().join("public");
    std::fs::create_dir(&public).unwrap();
    std::fs::set_permissions(&public, std::fs::Permissions::from_mode(0o755)).unwrap();
    configuration["state"] = json!("public/state.sqlite");
    write(&setup, configuration.clone());
    assert!(
        !run(&["init", "--config", setup.to_str().unwrap()])
            .status
            .success()
    );
    assert!(!public.join("state.sqlite").exists());
    assert_eq!(std::fs::metadata(&public).unwrap().mode() & 0o777, 0o755);
    configuration["state"] = json!("private/state.sqlite");
    write(&setup, configuration);
    let output = run(&["init", "--config", setup.to_str().unwrap()]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let receipt: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(receipt["permissions"], json!(["read", "message"]));
    assert_eq!(receipt["native_execution"], false);
    assert_eq!(
        std::fs::metadata(temp.path().join("private"))
            .unwrap()
            .mode()
            & 0o077,
        0
    );
    assert!(
        !run(&["init", "--config", setup.to_str().unwrap()])
            .status
            .success()
    );
    let scope = temp.path().join("scope.json");
    let secret = temp.path().join("mailbox.secret");
    let state = temp.path().join("private/state.sqlite");
    let now = bridge_mcp::mailbox::now_ms().unwrap();
    write(
        &scope,
        json!({"owner":owner,"service_id":source,"workspace_id":workspace,"send_to":recipient,"can_read":true,"expires_ms":now+60000}),
    );
    let output = run(&[
        "credentials",
        "issue",
        "--state",
        state.to_str().unwrap(),
        "--scope",
        scope.to_str().unwrap(),
        "--out",
        secret.to_str().unwrap(),
    ]);
    assert!(output.status.success());
    let credential: Value = serde_json::from_slice(&output.stdout).unwrap();
    let config = temp.path().join("server.json");
    write(
        &config,
        json!({"state":"private/state.sqlite","credential_file":"mailbox.secret","max_mailbox_messages":25}),
    );
    let output = run(&["doctor", "--config", config.to_str().unwrap()]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["scope"], "local_mailbox");
    assert_eq!(report["ready"], true);
    assert_eq!(report["native_execution"], false);
    assert_eq!(report["remote_chatgpt"], false);
    assert_eq!(report["checks"]["storage_backend"], "sqlite");
    assert!(
        report["checks"]["storage_operations"]
            .as_array()
            .unwrap()
            .contains(&json!("send_message_with_credential"))
    );
    assert_eq!(
        report["checks"]["tools"],
        json!(["get_connection_info", "read_messages", "send_message"])
    );
    let output = run(&[
        "credentials",
        "revoke",
        "--state",
        state.to_str().unwrap(),
        "--principal",
        &owner.to_string(),
        "--id",
        credential["credential_id"].as_str().unwrap(),
    ]);
    assert!(output.status.success());
    let output = run(&["doctor", "--config", config.to_str().unwrap()]);
    assert!(!output.status.success());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["ready"], false);
    assert!(
        !String::from_utf8_lossy(&output.stdout)
            .contains(&std::fs::read_to_string(secret).unwrap())
    );
}
