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

#[tokio::test]
async fn local_mailbox_list_reads_real_state_and_checks_grants() {
    use bridge_core::workspace::{Permission, WorkspaceRoot};
    use bridge_protocol::{requests::SendMessage, *};
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let temp = builder.tempdir().unwrap();
    let path = temp.path().join("state.sqlite");
    let store = bridge_store::Store::open(&path).await.unwrap();
    let owner = PrincipalId::new();
    let workspace = WorkspaceId::new();
    let service = ServiceId::new();
    store
        .register(
            owner,
            &Service {
                id: service,
                owner,
                name: "test".into(),
                kind: ServiceKind::Service,
                capabilities: Capabilities::default(),
            },
        )
        .await
        .unwrap();
    store
        .configure_workspace(
            owner,
            workspace,
            &WorkspaceRoot::open(temp.path()).unwrap(),
            0,
        )
        .await
        .unwrap();
    for p in [Permission::Read, Permission::Message] {
        store
            .set_workspace_grant(owner, workspace, service, p, true, 0)
            .await
            .unwrap();
    }
    let message = store
        .send_message(
            owner,
            &SendMessage {
                workspace_id: workspace,
                recipient: service,
                correlation_id: CorrelationId::new(),
                session_id: None,
                task_id: None,
                parent_message_id: None,
                body: MessagePayload::Question(MessageBody {
                    text: "review this".into(),
                }),
                artifacts: vec![],
                idempotency_key: "one".into(),
            },
            1,
        )
        .await
        .unwrap();
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_bridge"))
            .args([
                "messages",
                "list",
                "--state",
                path.to_str().unwrap(),
                "--principal",
                &owner.to_string(),
                "--workspace",
                &workspace.to_string(),
                "--recipient",
                &service.to_string(),
            ])
            .output()
            .unwrap()
    };
    let output = run();
    assert!(output.status.success());
    let page: Page<Message> = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(page.items[0].id, message.id);
    store
        .set_workspace_grant(owner, workspace, service, Permission::Read, false, 2)
        .await
        .unwrap();
    let output = run();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&output.stderr).contains("review this"));
}

#[test]
fn review_responses_require_an_interactive_operator_terminal() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_bridge"))
        .args([
            "approvals",
            "respond",
            "--state",
            "/does/not/exist",
            "--principal",
            "invalid",
            "--task",
            "invalid",
            "--id",
            "invalid",
        ])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("local interactive terminal"));
}
