use bridge_core::workspace::{Permission, WorkspaceRoot};
use bridge_protocol::*;
use bridge_store::{Store, credentials::CredentialScope, events::SubscriptionInput};
use serde_json::Value;

#[tokio::test]
async fn operator_can_inspect_and_remove_after_revocation_without_exposing_secrets() {
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let temp = builder.tempdir().unwrap();
    let path = temp.path().join("state.sqlite");
    let store = Store::open(&path).await.unwrap();
    let owner = PrincipalId::new();
    let workspace = WorkspaceId::new();
    let recipient = ServiceId::new();
    store
        .configure_workspace(
            owner,
            workspace,
            &WorkspaceRoot::open(temp.path()).unwrap(),
            0,
        )
        .await
        .unwrap();
    store
        .register(
            owner,
            &Service {
                id: recipient,
                owner,
                name: "node".into(),
                kind: ServiceKind::Service,
                capabilities: Capabilities::default(),
            },
        )
        .await
        .unwrap();
    for permission in [Permission::Read, Permission::Message] {
        store
            .set_workspace_grant(owner, workspace, recipient, permission, true, 0)
            .await
            .unwrap();
    }
    let now = bridge_mcp::mailbox::now_ms().unwrap();
    let credential = store
        .issue_mailbox_credential(
            &CredentialScope {
                owner,
                workspace_id: workspace,
                service_id: recipient,
                send_to: None,
                can_read: true,
                expires_ms: now + 600_000,
            },
            now,
        )
        .await
        .unwrap();
    for (id, expiry) in [
        ("sub_a", now + 1),
        ("sub_b", now + 60_000),
        ("sub_c", now + 60_000),
    ] {
        store
            .save_subscription(
                credential.secret(),
                SubscriptionInput {
                    id,
                    binding: "PRIVATE-BINDING",
                    workspace,
                    recipient,
                    callback: "https://callback.example/PRIVATE-CALLBACK",
                    secret: "PRIVATE-SIGNING-SECRET",
                    expires_ms: expiry,
                },
                now,
            )
            .await
            .unwrap();
    }
    store
        .send_message(
            owner,
            &requests::SendMessage {
                workspace_id: workspace,
                recipient,
                correlation_id: CorrelationId::new(),
                session_id: None,
                task_id: None,
                parent_message_id: None,
                body: MessagePayload::Status(MessageBody {
                    text: "PRIVATE-CONTENT".into(),
                }),
                artifacts: vec![],
                idempotency_key: "event-test".into(),
            },
            now + 2,
        )
        .await
        .unwrap();
    let claim = store
        .claim_event(credential.secret(), "PRIVATE-BINDING", now + 2)
        .await
        .unwrap()
        .unwrap();
    store
        .finish_event(&claim, false, true, now + 3)
        .await
        .unwrap();
    store
        .revoke_mailbox_credential(owner, credential.id, now + 4)
        .await
        .unwrap();
    store
        .set_workspace_grant(
            owner,
            workspace,
            recipient,
            Permission::Read,
            false,
            now + 4,
        )
        .await
        .unwrap();
    let page = store
        .list_event_subscriptions(owner, workspace, recipient, None, 100, now + 5)
        .await
        .unwrap();
    assert_eq!(
        page.items[0].state,
        bridge_store::events::SubscriptionState::Expired
    );
    assert_eq!(
        page.items[1].state,
        bridge_store::events::SubscriptionState::Stopped
    );
    assert_eq!(
        page.items[2].state,
        bridge_store::events::SubscriptionState::Enabled
    );
    assert!(
        store
            .list_event_subscriptions(PrincipalId::new(), workspace, recipient, None, 10, now)
            .await
            .is_err()
    );
    assert!(
        store
            .list_event_subscriptions(owner, workspace, recipient, None, 101, now)
            .await
            .is_err()
    );
    let cli = |verb: &str, principal: PrincipalId, extra: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_bridge"))
            .args(["events", verb, "--state"])
            .arg(&path)
            .args([
                "--principal",
                &principal.to_string(),
                "--workspace",
                &workspace.to_string(),
                "--recipient",
                &recipient.to_string(),
            ])
            .args(extra)
            .output()
            .unwrap()
    };
    let output = cli("list", owner, &["--limit", "1"]);
    assert!(output.status.success(), "{:?}", output);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(!text.contains("PRIVATE"));
    assert!(!text.contains("callback"));
    assert!(!text.contains("secret"));
    let page: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(page["next_cursor"], "sub_a");
    assert_eq!(page["items"][0]["pending_messages"], 1);
    let output = cli("list", owner, &["--cursor", "sub_a", "--limit", "2"]);
    assert!(output.status.success());
    let page: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(page["items"].as_array().unwrap().len(), 2);
    assert!(page["next_cursor"].is_null());
    assert!(
        !cli("remove", PrincipalId::new(), &["--id", "sub_b"])
            .status
            .success()
    );
    let output = cli("remove", owner, &["--id", "sub_b"]);
    assert!(output.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["removed"],
        true
    );
    let output = cli("remove", owner, &["--id", "sub_b"]);
    assert!(output.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["removed"],
        false
    );
    // An old in-flight acknowledgment cannot recreate an operator-removed subscription.
    store
        .finish_event(&claim, true, false, now + 6)
        .await
        .unwrap();
    let remaining = store
        .list_event_subscriptions(owner, workspace, recipient, None, 100, now + 7)
        .await
        .unwrap();
    assert_eq!(remaining.items.len(), 2);
    assert!(remaining.items.iter().all(|s| s.id != "sub_b"));
}
