use bridge_mcp::mailbox::{MailboxServer, now_ms, serve_io};
use bridge_protocol::{requests::*, *};
use bridge_store::{
    StorageBackend, StorageOperation, Store, StoreError, credentials::CredentialScope,
    messages::MailboxLimits,
};
use rmcp::{
    ClientLifecycleMode, ClientServiceExt,
    model::{CallToolRequestParams, ClientConfig, ProtocolVersion},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

/// Independent fixture: no SQLite, filesystem, SQL helpers or native execution.
struct ReadOnlyArchive {
    scope: CredentialScope,
    message: Message,
    revoked: Arc<AtomicBool>,
}
#[async_trait::async_trait]
impl StorageBackend for ReadOnlyArchive {
    fn name(&self) -> &'static str {
        "test_archive"
    }
    fn capabilities(&self) -> BTreeSet<StorageOperation> {
        BTreeSet::from([
            StorageOperation::MailboxCredentialScope,
            StorageOperation::ReadMessagesWithCredential,
        ])
    }
    async fn mailbox_credential_scope(
        &self,
        token: &str,
        now: i64,
    ) -> Result<CredentialScope, StoreError> {
        if token != "fixture-token"
            || self.revoked.load(Ordering::SeqCst)
            || now >= self.scope.expires_ms
        {
            return Err(
                BridgeError::new(ErrorCode::Unauthenticated, "Credential unavailable").into(),
            );
        }
        Ok(self.scope.clone())
    }
    async fn read_messages_with_credential(
        &self,
        token: &str,
        request: &ReadMessages,
        now: i64,
    ) -> Result<Page<Message>, StoreError> {
        let scope = self.mailbox_credential_scope(token, now).await?;
        if !scope.can_read
            || request.workspace_id != scope.workspace_id
            || request.recipient != scope.service_id
        {
            return Err(StoreError::Denied);
        }
        request.page.validate()?;
        Ok(Page {
            items: vec![self.message.clone()],
            next_cursor: None,
            coverage: "fixture_archive".into(),
        })
    }
}
fn arguments(value: Value) -> serde_json::Map<String, Value> {
    value.as_object().unwrap().clone()
}

#[tokio::test]
async fn legacy_and_modern_clients_use_read_only_backend_without_advertising_writes() {
    for modern in [false, true] {
        let owner = PrincipalId::new();
        let workspace = WorkspaceId::new();
        let service = ServiceId::new();
        let peer = ServiceId::new();
        let revoked = Arc::new(AtomicBool::new(false));
        let message = Message {
            workspace_id: workspace,
            schema_version: 1,
            id: MessageId::new(),
            correlation_id: CorrelationId::new(),
            sender: owner,
            sender_service: Some(peer),
            recipient: service,
            session_id: None,
            task_id: None,
            parent_message_id: None,
            timestamp_ms: now_ms().unwrap() as u64,
            body: MessagePayload::Status(MessageBody {
                text: "Read-only archive fixture".into(),
            }),
            artifacts: vec![],
            delivery_status: DeliveryStatus::Available,
        };
        let store = Arc::new(Store::from_backend(ReadOnlyArchive {
            // The credential permits sending, but the implementation cannot do it.
            scope: CredentialScope {
                owner,
                service_id: service,
                workspace_id: workspace,
                send_to: Some(peer),
                can_read: true,
                expires_ms: now_ms().unwrap() + 60_000,
            },
            message: message.clone(),
            revoked: revoked.clone(),
        }));
        let server = MailboxServer::new(store, "fixture-token".into(), MailboxLimits::default())
            .await
            .unwrap();
        let (client_io, server_io) = tokio::io::duplex(65536);
        let (read, write) = tokio::io::split(server_io);
        let server_task = tokio::spawn(serve_io(server, read, write));
        let lifecycle = if modern {
            ClientLifecycleMode::Discover {
                preferred_versions: vec![ProtocolVersion::V_2026_07_28],
            }
        } else {
            ClientLifecycleMode::Initialize
        };
        let client = ClientConfig::default()
            .serve_with_lifecycle(client_io, lifecycle)
            .await
            .unwrap();
        let tools = client.list_tools(None).await.unwrap().tools;
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0].name, "read_messages");
        let info = client
            .call_tool(CallToolRequestParams::new("get_connection_info"))
            .await
            .unwrap()
            .structured_content
            .unwrap();
        assert_eq!(info["workspace_id"], workspace.to_string());
        assert_eq!(info["recipient"], service.to_string());
        assert_eq!(info["send_to"], peer.to_string());
        assert_eq!(info["can_read"], true);
        assert_eq!(info["can_send"], false);
        assert_eq!(info["event_subscriptions_available"], false);
        let read_args = arguments(
            json!({"workspace_id":workspace,"recipient":service,"page":{"limit":10,"cursor":null}}),
        );
        for _ in 0..2 {
            let result = client
                .call_tool(
                    CallToolRequestParams::new("read_messages").with_arguments(read_args.clone()),
                )
                .await
                .unwrap();
            assert_ne!(result.is_error, Some(true));
            assert_eq!(
                result.structured_content.unwrap()["items"][0]["id"],
                message.id.to_string()
            );
        }
        let mut wrong = read_args.clone();
        wrong.insert("workspace_id".into(), json!(WorkspaceId::new()));
        let result = client
            .call_tool(CallToolRequestParams::new("read_messages").with_arguments(wrong))
            .await
            .unwrap();
        assert_eq!(result.is_error, Some(true));
        assert_eq!(
            result.structured_content.unwrap()["error"]["code"],
            "permission_denied"
        );
        let send_args = arguments(
            json!({"workspace_id":workspace,"recipient":peer,"correlation_id":CorrelationId::new(),
            "session_id":null,"task_id":null,"parent_message_id":null,"body":{"type":"status","payload":{"text":"must not be stored"}},
            "artifacts":[],"idempotency_key":"unsupported-write"}),
        );
        let result = client
            .call_tool(CallToolRequestParams::new("send_message").with_arguments(send_args))
            .await
            .unwrap();
        assert_eq!(result.is_error, Some(true));
        assert_eq!(
            result.structured_content.unwrap()["error"]["code"],
            "unsupported_operation"
        );
        revoked.store(true, Ordering::SeqCst);
        assert!(client.list_tools(None).await.is_err());
        let result = client
            .call_tool(CallToolRequestParams::new("get_connection_info"))
            .await
            .unwrap();
        assert_eq!(result.is_error, Some(true));
        assert_eq!(
            result.structured_content.unwrap()["error"]["code"],
            "unauthenticated"
        );

        let result = client
            .call_tool(CallToolRequestParams::new("read_messages").with_arguments(read_args))
            .await
            .unwrap();
        assert_eq!(result.is_error, Some(true));
        assert_eq!(
            result.structured_content.unwrap()["error"]["code"],
            "unauthenticated"
        );
        client.cancel().await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), server_task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }
}
