use bridge_adapter_codex::{
    approvals,
    client::{MAX_FRAME_BYTES, ReadOnlyClient},
    policy,
};
use bridge_core::workspace::WorkspaceRoot;
use bridge_protocol::{ApprovalDecision, ErrorCode};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, ReadHalf, WriteHalf};

type Client = ReadOnlyClient<ReadHalf<DuplexStream>, WriteHalf<DuplexStream>>;
type Peer = BufReader<DuplexStream>;
fn pair(timeout: Duration) -> (Client, Peer) {
    let (client, server) = tokio::io::duplex(4096);
    let (read, write) = tokio::io::split(client);
    (
        ReadOnlyClient::new(read, write, timeout),
        BufReader::new(server),
    )
}
async fn receive(peer: &mut Peer) -> Value {
    let mut line = String::new();
    peer.read_line(&mut line).await.unwrap();
    serde_json::from_str(&line).unwrap()
}
async fn send(peer: &mut Peer, value: Value) {
    let mut bytes = serde_json::to_vec(&value).unwrap();
    bytes.push(b'\n');
    peer.get_mut().write_all(&bytes).await.unwrap();
}
async fn handshake(peer: &mut Peer) {
    let request = receive(peer).await;
    assert_eq!(request["method"], "initialize");
    assert!(request.get("jsonrpc").is_none());
    assert_eq!(
        request["params"]["capabilities"]["explicitGatewayOauth"],
        true
    );
    assert!(
        request["params"]["capabilities"]
            .get("requiredHumanApproval")
            .is_none()
    );
    send(peer, json!({"id":request["id"],"result":{"userAgent":"fixture","platformOs":"linux","platformFamily":"unix","codexHome":"SECRET"}})).await;
    assert_eq!(receive(peer).await["method"], "initialized");
}

#[tokio::test]
async fn scoped_discovery_strips_history_and_inspects_without_loading_turns() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = WorkspaceRoot::open(dir.path()).unwrap();
    let cwd = workspace.identity().path.clone();
    let (mut client, mut peer) = pair(Duration::from_secs(2));
    let server = tokio::spawn(async move {
        handshake(&mut peer).await;
        let request = receive(&mut peer).await;
        assert_eq!(request["method"], "thread/list");
        assert_eq!(request["params"]["cwd"], cwd);
        assert_eq!(
            request["params"]["sourceKinds"],
            json!(["cli", "vscode", "exec", "appServer"])
        );
        assert_eq!(request["params"]["currentAccountOnly"], true);
        assert_eq!(request["params"]["useStateDbOnly"], true);
        send(&mut peer, json!({"method":"notification","params":{}})).await;
        let thread = json!({"id":"thread-1","cwd":cwd,"modelProvider":"openai","preview":"SECRET","turns":["SECRET"]});
        send(
            &mut peer,
            json!({"id":request["id"],"result":{"data":[thread],"nextCursor":null}}),
        )
        .await;
        let request = receive(&mut peer).await;
        assert_eq!(request["method"], "thread/read");
        assert_eq!(request["params"]["includeTurns"], false);
        send(
            &mut peer,
            json!({"id":request["id"],"result":{"thread":thread}}),
        )
        .await;
    });
    let info = client.initialize().await.unwrap();
    assert!(!serde_json::to_string(&info).unwrap().contains("SECRET"));
    let page = client.list_threads(&workspace, None, 10).await.unwrap();
    assert_eq!(page.data.len(), 1);
    assert!(!serde_json::to_string(&page).unwrap().contains("SECRET"));
    assert_eq!(
        client
            .thread_metadata(&workspace, "thread-1")
            .await
            .unwrap()
            .id,
        "thread-1"
    );
    server.await.unwrap();
}

#[tokio::test]
async fn discovery_rejects_cross_workspace_results() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = WorkspaceRoot::open(dir.path()).unwrap();
    let (mut client, mut peer) = pair(Duration::from_secs(2));
    let server = tokio::spawn(async move {
        handshake(&mut peer).await;
        let r = receive(&mut peer).await;
        send(&mut peer, json!({"id":r["id"],"result":{"data":[{"id":"other","cwd":"/unauthorized","modelProvider":"openai"}]}})).await;
    });
    client.initialize().await.unwrap();
    assert_eq!(
        client
            .list_threads(&workspace, None, 1)
            .await
            .unwrap_err()
            .code,
        ErrorCode::PermissionDenied
    );
    server.await.unwrap();
}

#[tokio::test]
async fn unexpected_approval_is_cancelled_and_connection_is_fenced() {
    let (mut client, mut peer) = pair(Duration::from_secs(2));
    let server = tokio::spawn(async move {
        receive(&mut peer).await;
        send(&mut peer, json!({"id":"approval-1","method":"item/commandExecution/requestApproval","params":{"command":"SECRET"}})).await;
        assert_eq!(
            receive(&mut peer).await,
            json!({"id":"approval-1","result":{"decision":"cancel"}})
        );
    });
    assert_eq!(
        client.initialize().await.unwrap_err().code,
        ErrorCode::ApprovalRequired
    );
    assert_eq!(
        client.initialize().await.unwrap_err().code,
        ErrorCode::AdapterUnavailable
    );
    server.await.unwrap();
}

#[tokio::test]
async fn invalid_frames_and_notification_flood_fail_closed() {
    for bytes in [
        b"not-json\n".to_vec(),
        b"{\"id\":999,\"result\":{}}\n".to_vec(),
        b"{\"id\":1,\"result\":{},\"error\":{}}\n".to_vec(),
        vec![b'x'; MAX_FRAME_BYTES + 1],
        b"{\"method\":\"notice\"}\n".repeat(129),
    ] {
        let (mut client, mut peer) = pair(Duration::from_secs(2));
        let server = tokio::spawn(async move {
            receive(&mut peer).await;
            let _ = peer.get_mut().write_all(&bytes).await;
        });
        assert_eq!(
            client.initialize().await.unwrap_err().code,
            ErrorCode::IncompatibleProtocol
        );
        assert_eq!(
            client.initialize().await.unwrap_err().code,
            ErrorCode::AdapterUnavailable
        );
        drop(client);
        server.await.unwrap();
    }
}

#[tokio::test]
async fn timeout_or_dropped_request_cannot_be_replayed() {
    let (mut client, _peer) = pair(Duration::from_millis(10));
    assert_eq!(
        client.initialize().await.unwrap_err().code,
        ErrorCode::DeadlineExceeded
    );
    assert_eq!(
        client.initialize().await.unwrap_err().code,
        ErrorCode::AdapterUnavailable
    );
    let (mut client, _peer) = pair(Duration::from_secs(2));
    assert!(
        tokio::time::timeout(Duration::from_millis(10), client.initialize())
            .await
            .is_err()
    );
    assert_eq!(
        client.initialize().await.unwrap_err().code,
        ErrorCode::AdapterUnavailable
    );
}

#[test]
fn approvals_preserve_native_identity_and_restrict_to_offered_one_off_choices() {
    let params = json!({"threadId":"thread","turnId":"turn","itemId":"item","kind":"humanCommand","command":"original","additionalPermissions":{"network":true},"availableDecisions":["decline","acceptForSession"]});
    let request =
        approvals::parse("item/commandExecution/requestApproval", &json!(12), &params).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&request.preview).unwrap(),
        params
    );
    assert!(approvals::response(&request, ApprovalDecision::AcceptOnce).is_err());
    assert_eq!(
        approvals::response(&request, ApprovalDecision::Decline).unwrap(),
        json!({"id":12,"result":{"decision":"decline"}})
    );
    let other = approvals::parse(
        "item/commandExecution/requestApproval",
        &json!("12"),
        &params,
    )
    .unwrap();
    assert_ne!(request.request_key, other.request_key);
    let mut unknown = params;
    unknown["kind"] = json!("newPrivilegedKind");
    assert!(
        approvals::parse(
            "item/commandExecution/requestApproval",
            &json!(12),
            &unknown
        )
        .is_err()
    );
    assert!(approvals::parse("unknown/requestApproval", &json!(12), &unknown).is_err());
}

#[test]
fn unhandled_requests_never_grant_permissions() {
    assert_eq!(
        approvals::deny_unhandled("item/permissions/requestApproval", json!(1))["result"],
        json!({"permissions":{},"scope":"turn"})
    );
    assert_eq!(
        approvals::deny_unhandled("mcpServer/elicitation/request", json!(1))["result"]["action"],
        "cancel"
    );
    assert_eq!(
        approvals::deny_unhandled("unknown", json!(1))["error"]["code"],
        -32601
    );
}

#[test]
fn legacy_policy_and_profile_names_do_not_prove_isolation() {
    for config in [
        json!({}),
        json!({"approval_policy":"never","sandbox_mode":"danger-full-access"}),
        json!({"approval_policy":"on-request","approvals_reviewer":"user","sandbox_mode":"workspace-write","activePermissionProfile":{"id":"safe"}}),
    ] {
        let assessment = policy::assess_config(&config);
        assert!(!assessment.execution_permitted);
        assert!(!assessment.reasons.is_empty());
    }
}

#[tokio::test]
async fn local_thread_methods_preserve_native_policy_and_refuse_active_threads() {
    let dir = tempfile::tempdir().unwrap();
    let root = WorkspaceRoot::open(dir.path()).unwrap();
    let cwd = root.identity().path.clone();
    let (mut client, mut peer) = pair(Duration::from_secs(2));
    let server = tokio::spawn(async move {
        handshake(&mut peer).await;
        let request = receive(&mut peer).await;
        assert_eq!(request["method"], "thread/start");
        assert_eq!(request["params"], json!({"cwd":cwd}));
        send(&mut peer,json!({"id":request["id"],"result":{"thread":{"id":"local","cwd":cwd,"modelProvider":"openai","status":{"type":"idle"}},"cwd":cwd,"sandbox":{"type":"workspaceWrite"},"approvalPolicy":"never","approvalsReviewer":"user"}})).await;
        let request = receive(&mut peer).await;
        assert_eq!(request["method"], "thread/resume");
        assert_eq!(
            request["params"],
            json!({"threadId":"local","excludeTurns":true})
        );
        send(&mut peer,json!({"id":request["id"],"result":{"thread":{"id":"local","cwd":cwd,"modelProvider":"openai","status":{"type":"active","activeFlags":[]}}}})).await;
    });
    client.initialize().await.unwrap();
    assert_eq!(client.local_start_thread(&root).await.unwrap().id, "local");
    assert_eq!(
        client
            .local_resume_thread(&root, "local")
            .await
            .unwrap_err()
            .code,
        ErrorCode::SessionBusy
    );
    server.await.unwrap();
}

#[tokio::test]
async fn reconciliation_uses_only_matching_recorded_terminal_turn() {
    let (mut client, mut peer) = pair(Duration::from_secs(2));
    let server = tokio::spawn(async move {
        handshake(&mut peer).await;
        let request = receive(&mut peer).await;
        assert_eq!(request["method"], "thread/turns/list");
        assert_eq!(request["params"]["threadId"], "saved-thread");
        assert_eq!(request["params"]["itemsView"], "full");
        send(&mut peer,json!({"id":request["id"],"result":{"data":[{"id":"another-turn","status":"completed","items":[]},{"id":"saved-turn","status":"inProgress","items":[]}],"nextCursor":null}})).await;
        let request = receive(&mut peer).await;
        assert_eq!(request["method"], "thread/turns/list");
        send(&mut peer,json!({"id":request["id"],"result":{"data":[{"id":"saved-turn","status":"completed","itemsView":"full","items":[{"type":"agentMessage","phase":"final_answer","text":"recovered result"}]}],"nextCursor":null}})).await;
    });
    client.initialize().await.unwrap();
    assert!(
        client
            .local_terminal_turn("saved-thread", "saved-turn")
            .await
            .unwrap()
            .is_none()
    );
    match client
        .local_terminal_turn("saved-thread", "saved-turn")
        .await
        .unwrap()
        .unwrap()
    {
        bridge_store::tasks::Completion::Succeeded {
            summary,
            changes_complete,
            ..
        } => {
            assert_eq!(summary, "recovered result");
            assert!(!changes_complete);
        }
        _ => panic!("wrong result"),
    }
    server.await.unwrap();
}
