use bridge_core::workspace::{Permission, WorkspaceRoot};
use bridge_mcp::mailbox::{MailboxServer, now_ms, serve_io};
use bridge_protocol::{requests::*, *};
use bridge_store::{Store, credentials::CredentialScope, messages::MailboxLimits};
use rmcp::{
    ClientLifecycleMode, ClientServiceExt, ServiceExt,
    model::{CallToolRequestParams, ClientConfig, ProtocolVersion},
};
use std::sync::Arc;

#[tokio::test]
async fn real_sdk_clients_exchange_durable_messages_and_reject_revoked_live_connections() {
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let temp = builder.tempdir().unwrap();
    let store = Arc::new(
        Store::open(&temp.path().join("state.sqlite"))
            .await
            .unwrap(),
    );
    let owner = PrincipalId::new();
    let workspace = WorkspaceId::new();
    let source = ServiceId::new();
    let destination = ServiceId::new();
    store
        .configure_workspace(
            owner,
            workspace,
            &WorkspaceRoot::open(temp.path()).unwrap(),
            0,
        )
        .await
        .unwrap();
    for id in [source, destination] {
        store
            .register(
                owner,
                &Service {
                    id,
                    owner,
                    name: "fixture".into(),
                    kind: ServiceKind::Service,
                    capabilities: Capabilities::default(),
                },
            )
            .await
            .unwrap();
        for p in [Permission::Read, Permission::Message] {
            store
                .set_workspace_grant(owner, workspace, id, p, true, 0)
                .await
                .unwrap();
        }
    }
    let now = now_ms().unwrap();
    let sender = store
        .issue_mailbox_credential(
            &CredentialScope {
                owner,
                workspace_id: workspace,
                service_id: source,
                send_to: Some(destination),
                can_read: false,
                expires_ms: now + 60_000,
            },
            now,
        )
        .await
        .unwrap();
    let reader = store
        .issue_mailbox_credential(
            &CredentialScope {
                owner,
                workspace_id: workspace,
                service_id: destination,
                send_to: None,
                can_read: true,
                expires_ms: now + 60_000,
            },
            now,
        )
        .await
        .unwrap();
    let (send_io, server_io) = tokio::io::duplex(65536);
    let (r, w) = tokio::io::split(server_io);
    let server = MailboxServer::new(
        store.clone(),
        sender.secret().into(),
        MailboxLimits::default(),
    )
    .await
    .unwrap();
    let send_task = tokio::spawn(serve_io(server, r, w));
    // Tunnel supervisors start the child before a user opens ChatGPT setup.
    tokio::time::sleep(std::time::Duration::from_secs(11)).await;
    assert!(
        !send_task.is_finished(),
        "Idle stdio must survive before initialization"
    );
    let send_client = ClientConfig::default().serve(send_io).await.unwrap();
    let (read_io, server_io) = tokio::io::duplex(65536);
    let (r, w) = tokio::io::split(server_io);
    let server = MailboxServer::new(
        store.clone(),
        reader.secret().into(),
        MailboxLimits::default(),
    )
    .await
    .unwrap();
    let read_task = tokio::spawn(serve_io(server, r, w));
    let read_client = ClientConfig::default()
        .serve_with_lifecycle(
            read_io,
            ClientLifecycleMode::Discover {
                preferred_versions: vec![ProtocolVersion::V_2026_07_28],
            },
        )
        .await
        .unwrap();
    let tools = send_client.list_tools(None).await.unwrap().tools;
    assert_eq!(tools.len(), 2);
    assert_eq!(tools[0].name, "send_message");
    assert!(tools[0].output_schema.is_some());
    assert_eq!(
        read_client.list_tools(None).await.unwrap().tools[0].name,
        "read_messages"
    );
    for (client, inbox, peer, can_read, can_send) in [
        (&send_client, source, Some(destination), false, true),
        (&read_client, destination, None, true, false),
    ] {
        let result = client
            .call_tool(CallToolRequestParams::new("get_connection_info"))
            .await
            .unwrap();
        assert_ne!(result.is_error, Some(true));
        let info = result.structured_content.unwrap();
        assert_eq!(
            info,
            serde_json::json!({
                "workspace_id": workspace, "recipient": inbox, "send_to": peer,
                "can_read": can_read, "can_send": can_send,
                "event_subscriptions_available": false, "automatic_project_updates": false,
                "native_execution": false
            })
        );
        for key in ["workspace_id", "recipient", "owner", "token"] {
            let args =
                serde_json::Map::from_iter([(key.into(), serde_json::json!(WorkspaceId::new()))]);
            assert!(
                client
                    .call_tool(
                        CallToolRequestParams::new("get_connection_info").with_arguments(args)
                    )
                    .await
                    .is_err()
            );
        }
    }
    let request = SendMessage {
        workspace_id: workspace,
        recipient: destination,
        correlation_id: CorrelationId::new(),
        session_id: None,
        task_id: None,
        parent_message_id: None,
        body: MessagePayload::Question(MessageBody {
            text: "Can you review this?".into(),
        }),
        artifacts: vec![],
        idempotency_key: "round-trip".into(),
    };
    let args = serde_json::to_value(&request)
        .unwrap()
        .as_object()
        .unwrap()
        .clone();
    let result = send_client
        .call_tool(CallToolRequestParams::new("send_message").with_arguments(args.clone()))
        .await
        .unwrap();
    assert_ne!(result.is_error, Some(true));
    let message: Message = serde_json::from_value(result.structured_content.unwrap()).unwrap();
    assert_eq!(message.sender_service, Some(source));
    let retry = send_client
        .call_tool(CallToolRequestParams::new("send_message").with_arguments(args.clone()))
        .await
        .unwrap();
    assert_eq!(
        retry.structured_content.unwrap()["id"],
        message.id.to_string()
    );
    let read = serde_json::to_value(ReadMessages {
        workspace_id: workspace,
        recipient: destination,
        page: Pagination::default(),
    })
    .unwrap()
    .as_object()
    .unwrap()
    .clone();
    let result = read_client
        .call_tool(CallToolRequestParams::new("read_messages").with_arguments(read.clone()))
        .await
        .unwrap();
    let page: Page<Message> = serde_json::from_value(result.structured_content.unwrap()).unwrap();
    assert_eq!(page.items[0].id, message.id);
    // Hidden tools are still denied if invoked by name; metadata is not authority.
    assert_eq!(
        send_client
            .call_tool(CallToolRequestParams::new("read_messages").with_arguments(read))
            .await
            .unwrap()
            .is_error,
        Some(true)
    );
    assert!(
        send_client
            .call_tool(CallToolRequestParams::new("delegate_task"))
            .await
            .is_err()
    );
    let mut forged = args.clone();
    forged.insert("sender_service".into(), serde_json::json!(destination));
    assert!(
        send_client
            .call_tool(CallToolRequestParams::new("send_message").with_arguments(forged))
            .await
            .is_err()
    );
    store
        .revoke_mailbox_credential(owner, sender.id, now_ms().unwrap())
        .await
        .unwrap();
    assert!(send_client.list_tools(None).await.is_err());
    let result = send_client
        .call_tool(CallToolRequestParams::new("get_connection_info"))
        .await
        .unwrap();
    assert_eq!(result.is_error, Some(true));
    assert_eq!(
        result.structured_content.unwrap()["error"]["code"],
        "unauthenticated"
    );

    let result = send_client
        .call_tool(CallToolRequestParams::new("send_message").with_arguments(args))
        .await
        .unwrap();
    assert_eq!(result.is_error, Some(true));
    assert_eq!(
        result.structured_content.unwrap()["error"]["code"],
        "unauthenticated"
    );
    store
        .set_workspace_grant(
            owner,
            workspace,
            destination,
            Permission::Read,
            false,
            now_ms().unwrap(),
        )
        .await
        .unwrap();
    let result = read_client
        .call_tool(CallToolRequestParams::new("get_connection_info"))
        .await
        .unwrap();
    assert_eq!(result.is_error, Some(true));
    assert!(
        result
            .structured_content
            .unwrap()
            .get("workspace_id")
            .is_none()
    );
    store
        .set_workspace_grant(
            owner,
            workspace,
            destination,
            Permission::Read,
            true,
            now_ms().unwrap(),
        )
        .await
        .unwrap();
    send_client.cancel().await.unwrap();
    read_client.cancel().await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), send_task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), read_task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    // The bounded production transport closes on malformed or oversized input.
    for bytes in [b"{SECRET_BAD_FRAME}\n".to_vec(), vec![b'x'; 128 * 1024 + 1]] {
        use tokio::io::AsyncWriteExt;
        let server = MailboxServer::new(
            store.clone(),
            reader.secret().into(),
            MailboxLimits::default(),
        )
        .await
        .unwrap();
        let (mut raw, io) = tokio::io::duplex(4096);
        let (r, w) = tokio::io::split(io);
        let task = tokio::spawn(serve_io(server, r, w));
        let _ = raw.write_all(&bytes).await;
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(2), task)
                .await
                .unwrap()
                .unwrap()
                .is_err()
        );
    }
    // Once bytes arrive, an incomplete handshake still has a finite deadline.
    {
        use tokio::io::AsyncWriteExt;
        let server = MailboxServer::new(
            store.clone(),
            reader.secret().into(),
            MailboxLimits::default(),
        )
        .await
        .unwrap();
        let (mut raw, io) = tokio::io::duplex(4096);
        let (r, w) = tokio::io::split(io);
        let task = tokio::spawn(serve_io(server, r, w));
        raw.write_all(b"{").await.unwrap();
        let error = tokio::time::timeout(std::time::Duration::from_secs(12), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::DeadlineExceeded);
    }
}
