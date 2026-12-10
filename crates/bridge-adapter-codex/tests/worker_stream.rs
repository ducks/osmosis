//! Scripted native peer over actual async byte streams, not a live model trial.
use bridge_adapter_codex::{
    client::ReadOnlyClient,
    worker::{self, WorkerLimits},
};
use bridge_core::workspace::{Permission, WorkspaceRoot};
use bridge_protocol::{approvals::ReviewResponse, requests::*, *};
use bridge_store::{
    Store,
    tasks::{Dispatch, TaskLimits},
};
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, ReadHalf, WriteHalf};
type Client = ReadOnlyClient<ReadHalf<DuplexStream>, WriteHalf<DuplexStream>>;
type Peer = BufReader<DuplexStream>;
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}
async fn send(peer: &mut Peer, value: Value) {
    peer.get_mut()
        .write_all(format!("{value}\n").as_bytes())
        .await
        .unwrap();
}
async fn read(peer: &mut Peer) -> Value {
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(3), peer.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    serde_json::from_str(&line).unwrap()
}
async fn client() -> (Client, Peer) {
    let (a, b) = tokio::io::duplex(4096);
    let (r, w) = tokio::io::split(a);
    let mut client = ReadOnlyClient::new(r, w, Duration::from_secs(2));
    let mut peer = BufReader::new(b);
    let (init, ()) = tokio::join!(client.initialize(), async {
        let request = read(&mut peer).await;
        send(&mut peer,json!({"id":request["id"],"result":{"userAgent":"fixture","platformOs":"linux","platformFamily":"unix"}})).await;
        assert_eq!(read(&mut peer).await["method"], "initialized");
    });
    init.unwrap();
    (client, peer)
}
struct Fixture {
    _dir: tempfile::TempDir,
    store: Arc<Store>,
    dispatch: Dispatch,
}
async fn fixture() -> Fixture {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let store = Arc::new(Store::open(&dir.path().join("state.sqlite")).await.unwrap());
    let owner = PrincipalId::new();
    let service = Service {
        id: ServiceId::new(),
        owner,
        name: "native fixture".into(),
        kind: ServiceKind::Agent,
        capabilities: Capabilities::default(),
    };
    store.register(owner, &service).await.unwrap();
    let session = Session {
        id: SessionId::new(),
        service_id: service.id,
        workspace_id: WorkspaceId::new(),
        active_task: None,
    };
    store
        .configure_workspace(
            owner,
            session.workspace_id,
            &WorkspaceRoot::open(dir.path()).unwrap(),
            now(),
        )
        .await
        .unwrap();
    for permission in [Permission::Read, Permission::Execute] {
        store
            .set_workspace_grant(
                owner,
                session.workspace_id,
                service.id,
                permission,
                true,
                now(),
            )
            .await
            .unwrap();
    }
    store.map_session(owner, &session, "thread").await.unwrap();
    let request = TaskSubmission::Delegate(DelegateTask {
        session_id: session.id,
        idempotency_key: "one".into(),
        timeout_seconds: 30,
        context: ContextBundle {
            schema_version: 1,
            id: BundleId::new(),
            parent: None,
            title: "fixture".into(),
            objective: "test review transport".into(),
            reference_material: vec![],
            constraints: vec![],
            decisions: vec![],
            open_questions: vec![],
            acceptance_criteria: vec![],
            provenance: vec![],
            artifacts: vec![],
        },
    });
    let task = store
        .enqueue_authorized(owner, &request, now(), TaskLimits::default())
        .await
        .unwrap();
    let dispatch = store
        .claim_next(now(), TaskLimits::default())
        .await
        .unwrap()
        .unwrap();
    store
        .acknowledge_dispatch(owner, task.task_id, &dispatch.token, "turn", now())
        .await
        .unwrap();
    Fixture {
        _dir: dir,
        store,
        dispatch,
    }
}
fn limits() -> WorkerLimits {
    WorkerLimits {
        poll_ms: 10,
        write_timeout_ms: 100,
        interrupt_grace_ms: 100,
        max_events: 100,
    }
}
async fn pending(
    store: &Store,
    owner: PrincipalId,
    task: TaskId,
) -> bridge_store::approvals::ReviewRecord {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Some(r) = store
                .reviews(owner, task, now())
                .await
                .unwrap()
                .into_iter()
                .find(|r| r.state == "pending")
            {
                return r;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap()
}
fn command(id: Value) -> Value {
    json!({"id":id,"method":"item/commandExecution/requestApproval","params":{"threadId":"thread","turnId":"turn","itemId":"cmd","command":"synthetic command; never executed","availableDecisions":["accept","cancel"]}})
}
fn terminal(status: &str) -> Value {
    json!({"method":"turn/completed","params":{"threadId":"thread","turn":{"id":"turn","status":status,"items":[]}}})
}

#[tokio::test]
async fn fragmented_request_survives_polling_and_exact_response_reaches_original_stream() {
    let f = fixture().await;
    let (client, mut peer) = client().await;
    let owner = f.dispatch.task.owner;
    let task = f.dispatch.task.receipt.task_id;
    let (result, ()) = tokio::join!(
        worker::drive(client, &f.store, &f.dispatch, limits()),
        async {
            let bytes = format!("{}\n", command(json!(17))).into_bytes();
            peer.get_mut().write_all(&bytes[..21]).await.unwrap();
            tokio::time::sleep(Duration::from_millis(40)).await;
            peer.get_mut().write_all(&bytes[21..]).await.unwrap();
            let request = pending(&f.store, owner, task).await;
            // This simulated operator decision applies only to an inert fixture peer.
            f.store
                .decide_review(
                    owner,
                    request.id,
                    &ReviewResponse::Decision {
                        decision: ApprovalDecision::AcceptOnce,
                    },
                    now(),
                )
                .await
                .unwrap();
            assert_eq!(
                read(&mut peer).await,
                json!({"id":17,"result":{"decision":"accept"}})
            );
            send(&mut peer,json!({"method":"serverRequest/resolved","params":{"threadId":"thread","requestId":17}})).await;
            send(&mut peer,json!({"method":"item/completed","params":{"threadId":"thread","turnId":"turn","item":{"id":"answer","type":"agentMessage","phase":"final_answer","text":"Native fixture answer"}}})).await;
            send(&mut peer, terminal("completed")).await;
        }
    );
    result.unwrap();
    let record = f.store.task(owner, task).await.unwrap().unwrap();
    assert_eq!(record.receipt.state, TaskState::Succeeded);
    match record.result.unwrap() {
        TaskResult::Complete {
            summary,
            changes_complete,
            ..
        } => {
            assert_eq!(summary, "Native fixture answer");
            assert!(!changes_complete);
        }
        _ => panic!("missing result"),
    }
    assert_eq!(
        f.store.reviews(owner, task, now()).await.unwrap()[0].state,
        "resolved"
    );
}

#[tokio::test]
async fn native_withdrawal_prevents_a_late_operator_decision() {
    let f = fixture().await;
    let (client, mut peer) = client().await;
    let owner = f.dispatch.task.owner;
    let task = f.dispatch.task.receipt.task_id;
    let (result, ()) = tokio::join!(
        worker::drive(client, &f.store, &f.dispatch, limits()),
        async {
            send(&mut peer, command(json!("17"))).await;
            let request = pending(&f.store, owner, task).await;
            send(&mut peer,json!({"method":"serverRequest/resolved","params":{"threadId":"thread","requestId":"17"}})).await;
            tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    if f.store.reviews(owner, task, now()).await.unwrap()[0].state == "resolved" {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
            assert!(
                f.store
                    .decide_review(
                        owner,
                        request.id,
                        &ReviewResponse::Decision {
                            decision: ApprovalDecision::AcceptOnce
                        },
                        now()
                    )
                    .await
                    .is_err()
            );
            send(&mut peer, terminal("completed")).await;
        }
    );
    result.unwrap();
}

#[tokio::test]
async fn interruption_receipt_does_not_release_session_without_terminal_evidence() {
    for confirm in [false, true] {
        let f = fixture().await;
        let (client, mut peer) = client().await;
        let owner = f.dispatch.task.owner;
        let task = f.dispatch.task.receipt.task_id;
        let (result, ()) = tokio::join!(
            worker::drive(client, &f.store, &f.dispatch, limits()),
            async {
                send(&mut peer, command(json!(1))).await;
                pending(&f.store, owner, task).await;
                f.store
                    .request_cancellation(owner, task, now())
                    .await
                    .unwrap();
                let request = read(&mut peer).await;
                assert_eq!(request["method"], "turn/interrupt");
                assert_eq!(
                    request["params"],
                    json!({"threadId":"thread","turnId":"turn"})
                );
                send(&mut peer, json!({"id":request["id"],"result":{}})).await;
                if confirm {
                    send(&mut peer, terminal("interrupted")).await;
                } else {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }
        );
        assert_eq!(result.is_ok(), confirm);
        assert_eq!(
            f.store
                .task(owner, task)
                .await
                .unwrap()
                .unwrap()
                .receipt
                .state,
            if confirm {
                TaskState::Cancelled
            } else {
                TaskState::OutcomeUnknown
            }
        );
    }
}

#[tokio::test]
async fn missing_patch_evidence_is_cancelled_without_becoming_an_approvable_request() {
    let f = fixture().await;
    let (client, mut peer) = client().await;
    let (result, ()) = tokio::join!(
        worker::drive(client, &f.store, &f.dispatch, limits()),
        async {
            send(&mut peer,json!({"id":5,"method":"item/fileChange/requestApproval","params":{"threadId":"thread","turnId":"turn","itemId":"patch"}})).await;
            assert_eq!(
                read(&mut peer).await,
                json!({"id":5,"result":{"decision":"cancel"}})
            );
            assert_eq!(read(&mut peer).await["method"], "turn/interrupt");
            send(&mut peer, terminal("interrupted")).await;
        }
    );
    result.unwrap();
    assert!(
        f.store
            .reviews(
                f.dispatch.task.owner,
                f.dispatch.task.receipt.task_id,
                now()
            )
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn disconnect_and_wrong_turn_never_become_success() {
    for wrong_turn in [false, true] {
        let f = fixture().await;
        let (client, mut peer) = client().await;
        let (result, ()) = tokio::join!(
            worker::drive(client, &f.store, &f.dispatch, limits()),
            async {
                if wrong_turn {
                    let mut frame = terminal("completed");
                    frame["params"]["turn"]["id"] = json!("wrong");
                    send(&mut peer, frame).await;
                }
                drop(peer);
            }
        );
        assert!(result.is_err());
        assert_eq!(
            f.store
                .task(f.dispatch.task.owner, f.dispatch.task.receipt.task_id)
                .await
                .unwrap()
                .unwrap()
                .receipt
                .state,
            TaskState::OutcomeUnknown
        );
    }
}

#[tokio::test]
async fn replacing_connection_fences_old_worker_without_poisoning_new_owner() {
    let f = fixture().await;
    let (client, mut peer) = client().await;
    let (result, ()) = tokio::join!(
        worker::drive(client, &f.store, &f.dispatch, limits()),
        async {
            send(&mut peer, command(json!(1))).await;
            pending(
                &f.store,
                f.dispatch.task.owner,
                f.dispatch.task.receipt.task_id,
            )
            .await;
            let new = f
                .store
                .open_review_connection(
                    f.dispatch.task.owner,
                    f.dispatch.task.receipt.task_id,
                    &f.dispatch.token,
                    now(),
                )
                .await
                .unwrap();
            send(&mut peer, terminal("completed")).await;
            tokio::time::sleep(Duration::from_millis(40)).await;
            assert_eq!(
                f.store
                    .current_review_task(&new)
                    .await
                    .unwrap()
                    .receipt
                    .state,
                TaskState::WaitingForApproval
            );
        }
    );
    assert!(result.is_err());
    assert_eq!(
        f.store
            .task(f.dispatch.task.owner, f.dispatch.task.receipt.task_id)
            .await
            .unwrap()
            .unwrap()
            .receipt
            .state,
        TaskState::WaitingForApproval
    );
}

#[tokio::test]
async fn file_review_includes_proposed_diff_and_legacy_answer_is_retained() {
    let f = fixture().await;
    let (client, mut peer) = client().await;
    let (result, ()) = tokio::join!(
        worker::drive(client, &f.store, &f.dispatch, limits()),
        async {
            let item = json!({"id":"patch","type":"fileChange","status":"inProgress","changes":[{"path":"fixture.rs","kind":{"type":"add"},"diff":"+fixture"}]});
            send(&mut peer,json!({"method":"item/started","params":{"threadId":"thread","turnId":"turn","item":item}})).await;
            send(&mut peer,json!({"id":5,"method":"item/fileChange/requestApproval","params":{"threadId":"thread","turnId":"turn","itemId":"patch"}})).await;
            let request = pending(
                &f.store,
                f.dispatch.task.owner,
                f.dispatch.task.receipt.task_id,
            )
            .await;
            let preview: Value = serde_json::from_str(&request.prompt.preview).unwrap();
            assert_eq!(preview["nativeItem"], item);
            f.store
                .decide_review(
                    f.dispatch.task.owner,
                    request.id,
                    &ReviewResponse::Decision {
                        decision: ApprovalDecision::Decline,
                    },
                    now(),
                )
                .await
                .unwrap();
            assert_eq!(
                read(&mut peer).await,
                json!({"id":5,"result":{"decision":"decline"}})
            );
            send(&mut peer,json!({"method":"item/completed","params":{"threadId":"thread","turnId":"turn","item":{"id":"answer","type":"agentMessage","text":"Legacy model answer"}}})).await;
            send(&mut peer, terminal("completed")).await;
        }
    );
    result.unwrap();
    match f
        .store
        .task(f.dispatch.task.owner, f.dispatch.task.receipt.task_id)
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap()
    {
        TaskResult::Complete { summary, .. } => assert_eq!(summary, "Legacy model answer"),
        _ => panic!("missing result"),
    }
}

#[tokio::test]
async fn native_user_input_response_is_delivered_without_becoming_a_general_grant() {
    let f = fixture().await;
    let (client, mut peer) = client().await;
    let (result, ()) = tokio::join!(
        worker::drive(client, &f.store, &f.dispatch, limits()),
        async {
            send(&mut peer,json!({"id":"input","method":"item/tool/requestUserInput","params":{"threadId":"thread","turnId":"turn","itemId":"tool","isBlocking":true,"questions":[{"id":"approval","header":"Tool request","question":"Allow this fixture?","options":[{"label":"Decline","description":"Skip"},{"label":"Accept","description":"Once"}]}]}})).await;
            let request = pending(
                &f.store,
                f.dispatch.task.owner,
                f.dispatch.task.receipt.task_id,
            )
            .await;
            f.store
                .decide_review(
                    f.dispatch.task.owner,
                    request.id,
                    &ReviewResponse::Answers {
                        answers: std::collections::BTreeMap::from([(
                            "approval".into(),
                            "Decline".into(),
                        )]),
                    },
                    now(),
                )
                .await
                .unwrap();
            assert_eq!(
                read(&mut peer).await,
                json!({"id":"input","result":{"answers":{"approval":{"answers":["Decline"]}}}})
            );
            send(&mut peer, terminal("completed")).await;
        }
    );
    result.unwrap();
}

#[tokio::test]
async fn event_flood_is_bounded_and_unconfirmed_turn_remains_reserved() {
    let f = fixture().await;
    let (client, mut peer) = client().await;
    let limited = WorkerLimits {
        max_events: 2,
        ..limits()
    };
    let (result, ()) = tokio::join!(
        worker::drive(client, &f.store, &f.dispatch, limited),
        async {
            for _ in 0..3 {
                send(
                    &mut peer,
                    json!({"method":"unrecognized/status","params":{}}),
                )
                .await;
            }
        }
    );
    assert_eq!(result.unwrap_err().code, ErrorCode::DeadlineExceeded);
    assert_eq!(
        f.store
            .task(f.dispatch.task.owner, f.dispatch.task.receipt.task_id)
            .await
            .unwrap()
            .unwrap()
            .receipt
            .state,
        TaskState::OutcomeUnknown
    );
}
