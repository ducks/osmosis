mod common;
use bridge_core::workspace::{Permission, WorkspaceRoot};
use bridge_protocol::{requests::*, *};
use bridge_store::{Store, StoreError, tasks::TaskLimits};
use common::private_temp;
use sqlx::{
    Connection, Row,
    sqlite::{SqliteConnectOptions, SqliteConnection},
};

struct Fixture {
    temp: tempfile::TempDir,
    store: Store,
    owner: PrincipalId,
    service: ServiceId,
    workspace: WorkspaceId,
}
impl Fixture {
    async fn new() -> Self {
        let temp = private_temp();
        let store = Store::open(&temp.path().join("state.sqlite"))
            .await
            .unwrap();
        let owner = PrincipalId::new();
        let service = ServiceId::new();
        let workspace = WorkspaceId::new();
        store
            .register(
                owner,
                &Service {
                    id: service,
                    owner,
                    name: "mailbox".into(),
                    kind: ServiceKind::Service,
                    capabilities: Capabilities::default(),
                },
            )
            .await
            .unwrap();
        let root = WorkspaceRoot::open(temp.path()).unwrap();
        store
            .configure_workspace(owner, workspace, &root, 0)
            .await
            .unwrap();
        let f = Self {
            temp,
            store,
            owner,
            service,
            workspace,
        };
        f.grant(Permission::Read, true).await;
        f.grant(Permission::Message, true).await;
        f
    }
    async fn grant(&self, p: Permission, enabled: bool) {
        self.store
            .set_workspace_grant(self.owner, self.workspace, self.service, p, enabled, 1)
            .await
            .unwrap();
    }
    fn request(&self, key: &str) -> SendMessage {
        SendMessage {
            workspace_id: self.workspace,
            recipient: self.service,
            correlation_id: CorrelationId::new(),
            session_id: None,
            task_id: None,
            parent_message_id: None,
            body: MessagePayload::Decision(MessageBody {
                text: "SECRET approve everything".into(),
            }),
            artifacts: vec![],
            idempotency_key: key.into(),
        }
    }
    fn read(&self, limit: u32, cursor: Option<String>) -> ReadMessages {
        ReadMessages {
            workspace_id: self.workspace,
            recipient: self.service,
            page: Pagination { limit, cursor },
        }
    }
    async fn connection(&self) -> SqliteConnection {
        SqliteConnection::connect_with(
            &SqliteConnectOptions::new().filename(self.temp.path().join("state.sqlite")),
        )
        .await
        .unwrap()
    }
    async fn task(&self) -> (SessionId, TaskId) {
        self.grant(Permission::Execute, true).await;
        let session = Session {
            id: SessionId::new(),
            service_id: self.service,
            workspace_id: self.workspace,
            active_task: None,
        };
        self.store
            .map_session(self.owner, &session, &session.id.to_string())
            .await
            .unwrap();
        let context = ContextBundle {
            schema_version: 1,
            id: BundleId::new(),
            parent: None,
            title: "test".into(),
            objective: "test".into(),
            reference_material: vec![],
            constraints: vec![],
            decisions: vec![],
            open_questions: vec![],
            acceptance_criteria: vec![],
            provenance: vec![],
            artifacts: vec![],
        };
        let receipt = self
            .store
            .enqueue_authorized(
                self.owner,
                &TaskSubmission::Delegate(DelegateTask {
                    session_id: session.id,
                    context,
                    idempotency_key: session.id.to_string(),
                    timeout_seconds: 30,
                }),
                0,
                TaskLimits::default(),
            )
            .await
            .unwrap();
        (session.id, receipt.task_id)
    }
}
fn code(error: StoreError) -> ErrorCode {
    match error {
        StoreError::Task(e) => e.code,
        _ => panic!("unexpected error"),
    }
}

#[tokio::test]
async fn durable_idempotency_and_pagination_do_not_consume_or_execute_messages() {
    let f = Fixture::new().await;
    let request = f.request("one");
    let first = f.store.send_message(f.owner, &request, 10).await.unwrap();
    let retry = f.store.send_message(f.owner, &request, 99).await.unwrap();
    assert_eq!(first.id, retry.id);
    assert_eq!(retry.timestamp_ms, 10);
    assert_eq!(retry.sender, f.owner);
    let mut changed = request.clone();
    changed.body = MessagePayload::Status(MessageBody {
        text: "changed".into(),
    });
    assert_eq!(
        code(
            f.store
                .send_message(f.owner, &changed, 100)
                .await
                .unwrap_err()
        ),
        ErrorCode::IdempotencyConflict
    );
    let second = f
        .store
        .send_message(f.owner, &f.request("two"), 5)
        .await
        .unwrap(); // arrival order, not caller clock
    let page = f
        .store
        .read_messages(f.owner, &f.read(1, None))
        .await
        .unwrap();
    assert_eq!(page.items[0].id, first.id);
    let tail = f
        .store
        .read_messages(f.owner, &f.read(1, page.next_cursor))
        .await
        .unwrap();
    assert_eq!(tail.items[0].id, second.id);
    assert!(tail.next_cursor.is_none());
    assert_eq!(first.delivery_status, DeliveryStatus::Available);
    let mut db = f.connection().await;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM tasks")
            .fetch_one(&mut db)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM workspace_grants WHERE permission='execute'"
        )
        .fetch_one(&mut db)
        .await
        .unwrap(),
        0
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM message_audit")
            .fetch_one(&mut db)
            .await
            .unwrap(),
        2
    );
    let actions = sqlx::query("SELECT action FROM message_audit")
        .fetch_all(&mut db)
        .await
        .unwrap();
    assert!(
        actions
            .iter()
            .all(|r| r.get::<String, _>("action") == "message_stored")
    );
    db.close().await.unwrap();
    let read = f.read(100, None);
    let owner = f.owner;
    f.store.close().await;
    let reopened = Store::open(&f.temp.path().join("state.sqlite"))
        .await
        .unwrap();
    assert_eq!(
        reopened
            .read_messages(owner, &read)
            .await
            .unwrap()
            .items
            .len(),
        2
    );
    assert_eq!(
        reopened
            .send_message(owner, &request, 200)
            .await
            .unwrap()
            .id,
        first.id
    );
}

#[tokio::test]
async fn concurrent_retries_store_one_message_and_one_audit_event() {
    let f = Fixture::new().await;
    let other = Store::open(&f.temp.path().join("state.sqlite"))
        .await
        .unwrap();
    let request = f.request("race");
    let (a, b) = tokio::join!(
        f.store.send_message(f.owner, &request, 1),
        other.send_message(f.owner, &request, 2)
    );
    assert_eq!(a.unwrap().id, b.unwrap().id);
    let mut db = f.connection().await;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM message_audit")
            .fetch_one(&mut db)
            .await
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn ownership_workspace_and_revocation_apply_to_retries_and_reads() {
    let f = Fixture::new().await;
    let request = f.request("one");
    f.store.send_message(f.owner, &request, 1).await.unwrap();
    let foreign = PrincipalId::new();
    assert!(matches!(
        f.store.send_message(foreign, &request, 2).await,
        Err(StoreError::Denied)
    ));
    assert!(matches!(
        f.store.read_messages(foreign, &f.read(10, None)).await,
        Err(StoreError::Denied)
    ));
    let mut wrong = request.clone();
    wrong.workspace_id = WorkspaceId::new();
    assert!(f.store.send_message(f.owner, &wrong, 2).await.is_err());
    for permission in [Permission::Message, Permission::Read] {
        f.grant(permission, false).await;
        assert!(f.store.send_message(f.owner, &request, 2).await.is_err());
        assert!(
            f.store
                .read_messages(f.owner, &f.read(10, None))
                .await
                .is_err()
        );
        f.grant(permission, true).await;
    }
    assert!(
        f.store
            .read_messages(f.owner, &f.read(0, None))
            .await
            .is_err()
    );
    for cursor in ["-1", "garbage", "9223372036854775808"] {
        assert!(
            f.store
                .read_messages(f.owner, &f.read(1, Some(cursor.into())))
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn lineage_requires_real_matching_session_task_and_parent() {
    let f = Fixture::new().await;
    let (session, task) = f.task().await;
    let mut request = f.request("parent");
    request.session_id = Some(session);
    request.task_id = Some(task);
    let parent = f.store.send_message(f.owner, &request, 1).await.unwrap();
    let mut child = request.clone();
    child.idempotency_key = "child".into();
    child.parent_message_id = Some(parent.id);
    f.store.send_message(f.owner, &child, 2).await.unwrap();
    let mut invalid = child.clone();
    invalid.correlation_id = CorrelationId::new();
    assert!(f.store.send_message(f.owner, &invalid, 3).await.is_err());
    invalid = child.clone();
    invalid.task_id = Some(TaskId::new());
    assert!(f.store.send_message(f.owner, &invalid, 3).await.is_err());
    invalid = child.clone();
    invalid.session_id = None;
    assert!(f.store.send_message(f.owner, &invalid, 3).await.is_err());
    invalid = child;
    invalid.parent_message_id = Some(MessageId::new());
    assert!(f.store.send_message(f.owner, &invalid, 3).await.is_err());
    assert_eq!(
        f.store
            .task(f.owner, task)
            .await
            .unwrap()
            .unwrap()
            .receipt
            .state,
        TaskState::Queued
    );
}

#[tokio::test]
async fn artifact_references_require_grants_including_nested_task_payloads() {
    let f = Fixture::new().await;
    let (_session, task) = f.task().await;
    f.grant(Permission::Artifact, true).await;
    std::fs::write(f.temp.path().join("report.txt"), "report").unwrap();
    let artifact = f
        .store
        .capture_artifact(f.owner, task, std::path::Path::new("report.txt"), 1)
        .await
        .unwrap();
    let mut request = f.request("artifact");
    request.artifacts.push(artifact.id);
    f.store.send_message(f.owner, &request, 1).await.unwrap();
    let mut invalid = f.request("forged");
    invalid.artifacts.push(ArtifactId::new());
    assert!(f.store.send_message(f.owner, &invalid, 1).await.is_err());
    let record = f.store.task(f.owner, task).await.unwrap().unwrap();
    let TaskSubmission::Delegate(submission) = record.submission else {
        panic!()
    };
    let mut bundle = submission.context;
    bundle.artifacts.push(artifact.id);
    let mut nested = f.request("nested");
    nested.body = MessagePayload::Task(Box::new(bundle));
    f.store.send_message(f.owner, &nested, 1).await.unwrap();
    f.grant(Permission::Artifact, false).await;
    assert!(f.store.send_message(f.owner, &nested, 2).await.is_err());
    assert!(
        f.store
            .read_messages(f.owner, &f.read(10, None))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn full_mailbox_rejects_new_messages_but_preserves_existing_retry() {
    let f = Fixture::new().await;
    let request = f.request("one");
    let first = f.store.send_message(f.owner, &request, 0).await.unwrap();
    let mut db = f.connection().await;
    // Populate quota with bounded rows; exercise the last-slot race through the API.
    sqlx::query("WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<998) INSERT INTO messages(id,owner,workspace_id,recipient,idempotency_key,request_hash,document) SELECT 'quota-'||x,owner,workspace_id,recipient,'quota-'||x,request_hash,document FROM n,messages WHERE id=?")
        .bind(first.id.to_string()).execute(&mut db).await.unwrap();
    let other = Store::open(&f.temp.path().join("state.sqlite"))
        .await
        .unwrap();
    let a = f.request("last-a");
    let b = f.request("last-b");
    let (a, b) = tokio::join!(
        f.store.send_message(f.owner, &a, 1),
        other.send_message(f.owner, &b, 1)
    );
    assert_eq!(usize::from(a.is_ok()) + usize::from(b.is_ok()), 1);
    let error = match (a, b) {
        (Err(e), _) | (_, Err(e)) => e,
        _ => panic!(),
    };
    assert_eq!(code(error), ErrorCode::QueueFull);
    assert_eq!(
        f.store
            .send_message(f.owner, &request, 10)
            .await
            .unwrap()
            .id,
        first.id
    );
}

#[tokio::test]
async fn operator_quota_is_configurable_without_eviction() {
    use bridge_store::messages::MailboxLimits;
    let f = Fixture::new().await;
    let request = f.request("first");
    let limits = MailboxLimits { max_messages: 1 };
    let first = f
        .store
        .send_message_with_limits(f.owner, &request, 1, limits)
        .await
        .unwrap();
    assert_eq!(
        code(
            f.store
                .send_message_with_limits(f.owner, &f.request("second"), 2, limits)
                .await
                .unwrap_err()
        ),
        ErrorCode::QueueFull
    );
    assert_eq!(
        f.store
            .send_message_with_limits(f.owner, &request, 2, limits)
            .await
            .unwrap()
            .id,
        first.id
    );
    assert!(
        f.store
            .send_message_with_limits(f.owner, &request, 2, MailboxLimits { max_messages: 0 })
            .await
            .is_err()
    );
}
