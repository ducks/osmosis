#![cfg(unix)]
use bridge_core::workspace::{Permission, WorkspaceRoot};
use bridge_protocol::*;
use bridge_store::{Store, credentials::CredentialScope};
use rmcp::{ServiceExt, model::CallToolRequestParams};
use std::{
    os::unix::fs::{MetadataExt, PermissionsExt},
    process::Stdio,
};

#[tokio::test]
async fn issued_private_credential_drives_real_stdio_mcp_and_revocation() {
    let temp = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let path = temp.path().join("state.sqlite");
    let store = Store::open(&path).await.unwrap();
    let owner = PrincipalId::new();
    let workspace = WorkspaceId::new();
    let service = ServiceId::new();
    store
        .register(
            owner,
            &Service {
                id: service,
                owner,
                name: "local-service".into(),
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
    let scope = CredentialScope {
        owner,
        service_id: service,
        workspace_id: workspace,
        send_to: Some(service),
        can_read: true,
        expires_ms: bridge_mcp::mailbox::now_ms().unwrap() + 60000,
    };
    let scope_path = temp.path().join("scope.json");
    std::fs::write(&scope_path, serde_json::to_vec(&scope).unwrap()).unwrap();
    let credential_path = temp.path().join("credential");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_bridge"))
        .args([
            "credentials",
            "issue",
            "--state",
            path.to_str().unwrap(),
            "--scope",
            scope_path.to_str().unwrap(),
            "--out",
            credential_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let receipt: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let credential_id = receipt["credential_id"].as_str().unwrap();
    let secret = std::fs::read_to_string(&credential_path).unwrap();
    assert!(!String::from_utf8_lossy(&output.stdout).contains(&secret));
    assert_eq!(
        std::fs::metadata(&credential_path).unwrap().mode() & 0o077,
        0
    );
    let config_path = temp.path().join("serve.json");
    std::fs::write(&config_path,serde_json::to_vec(&serde_json::json!({"state":"state.sqlite","credential_file":"credential","max_mailbox_messages":10})).unwrap()).unwrap();
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_bridge"))
        .args([
            "serve",
            "--stdio",
            "--config",
            config_path.to_str().unwrap(),
        ])
        .env("RUST_LOG", "trace")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let client =
        ().serve((child.stdout.take().unwrap(), child.stdin.take().unwrap()))
            .await
            .unwrap();
    assert_eq!(client.list_tools(None).await.unwrap().tools.len(), 3);
    let args=serde_json::json!({"workspace_id":workspace,"recipient":service,"correlation_id":CorrelationId::new(),"session_id":null,"task_id":null,"parent_message_id":null,"body":{"type":"question","payload":{"text":"SECRET_PROMPT_NEVER_LOG"}},"artifacts":[],"idempotency_key":"stdio"}).as_object().unwrap().clone();
    let message = client
        .call_tool(CallToolRequestParams::new("send_message").with_arguments(args.clone()))
        .await
        .unwrap();
    assert_ne!(message.is_error, Some(true));
    let read=serde_json::json!({"workspace_id":workspace,"recipient":service,"page":{"limit":10,"cursor":null}}).as_object().unwrap().clone();
    let page = client
        .call_tool(CallToolRequestParams::new("read_messages").with_arguments(read))
        .await
        .unwrap();
    assert_eq!(
        page.structured_content.unwrap()["items"][0]["sender_service"],
        service.to_string()
    );
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_bridge"))
        .args([
            "credentials",
            "revoke",
            "--state",
            path.to_str().unwrap(),
            "--principal",
            &owner.to_string(),
            "--id",
            credential_id,
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        client
            .call_tool(CallToolRequestParams::new("send_message").with_arguments(args))
            .await
            .unwrap()
            .is_error,
        Some(true)
    );
    client.cancel().await.unwrap();
    let output = tokio::time::timeout(std::time::Duration::from_secs(3), child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    assert!(output.status.success());
    let logs = String::from_utf8_lossy(&output.stderr);
    assert!(!logs.contains(&secret));
    assert!(!logs.contains("SECRET_PROMPT_NEVER_LOG"));
    std::fs::set_permissions(&credential_path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_bridge"))
        .args([
            "serve",
            "--stdio",
            "--config",
            config_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
}
