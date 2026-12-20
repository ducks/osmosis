mod common;
use bridge_core::workspace::{Permission, WorkspaceRoot};
use bridge_protocol::{requests::*, *};
use bridge_store::{
    Store,
    messages::MailboxLimits,
    project_updates::ProjectSubscription,
    tasks::{Completion, Dispatch, TaskLimits},
};
use sqlx::{
    Connection,
    sqlite::{SqliteConnectOptions, SqliteConnection},
};

struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    owner: PrincipalId,
    route: ProjectSubscription,
}
impl Fixture {
    async fn new() -> Self {
        let dir = common::private_temp();
        let store = Store::open(&dir.path().join("state.sqlite")).await.unwrap();
        let owner = PrincipalId::new();
        let workspace = WorkspaceId::new();
        store
            .configure_workspace(
                owner,
                workspace,
                &WorkspaceRoot::open(dir.path()).unwrap(),
                0,
            )
            .await
            .unwrap();
        let source = ServiceId::new();
        let recipient = ServiceId::new();
        for id in [source, recipient] {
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
            for p in [
                Permission::Read,
                Permission::Message,
                Permission::Execute,
                Permission::Artifact,
            ] {
                store
                    .set_workspace_grant(owner, workspace, id, p, true, 0)
                    .await
                    .unwrap();
            }
        }
        let route = ProjectSubscription {
            id: "project".into(),
            workspace_id: workspace,
            source_service: source,
            recipient,
            max_attempts: 2,
            retry_delay_ms: 100,
            summary_bytes: 128,
        };
        Self {
            dir,
            store,
            owner,
            route,
        }
    }
    async fn subscribe(&self) {
        assert!(
            self.store
                .configure_project_subscription(self.owner, &self.route, 0)
                .await
                .unwrap()
        );
    }
    async fn queue(&self) -> TaskReceipt {
        let session = Session {
            id: SessionId::new(),
            service_id: self.route.source_service,
            workspace_id: self.route.workspace_id,
            active_task: None,
        };
        self.store
            .map_session(self.owner, &session, &format!("native-{}", session.id))
            .await
            .unwrap();
        let request = TaskSubmission::Delegate(DelegateTask {
            session_id: session.id,
            idempotency_key: session.id.to_string(),
            timeout_seconds: 30,
            context: ContextBundle {
                schema_version: 1,
                id: BundleId::new(),
                parent: None,
                title: "test".into(),
                objective: "PRIVATE PROMPT".into(),
                reference_material: vec![],
                constraints: vec![],
                decisions: vec![],
                open_questions: vec![],
                acceptance_criteria: vec![],
                provenance: vec![],
                artifacts: vec![],
            },
        });
        self.store
            .enqueue_authorized(self.owner, &request, 0, TaskLimits::default())
            .await
            .unwrap()
    }
    async fn running(&self) -> Dispatch {
        let receipt = self.queue().await;
        let d = self
            .store
            .claim_task(self.owner, receipt.task_id, 1, TaskLimits::default())
            .await
            .unwrap()
            .unwrap();
        self.store
            .acknowledge_dispatch(self.owner, receipt.task_id, &d.token, "turn", 2)
            .await
            .unwrap();
        d
    }
    async fn done(&self) -> TaskId {
        let d = self.running().await;
        self.store
            .complete(
                self.owner,
                d.task.receipt.task_id,
                &d.token,
                "turn",
                success(),
                3,
            )
            .await
            .unwrap();
        d.task.receipt.task_id
    }
    async fn publish(
        &self,
        now: i64,
        quota: u32,
    ) -> Option<bridge_store::project_updates::ProjectUpdate> {
        self.store
            .publish_project_update(
                self.owner,
                self.route.workspace_id,
                self.route.source_service,
                now,
                MailboxLimits {
                    max_messages: quota,
                },
            )
            .await
            .unwrap()
    }
    async fn messages(&self) -> Vec<Message> {
        self.store
            .read_messages(
                self.owner,
                &ReadMessages {
                    workspace_id: self.route.workspace_id,
                    recipient: self.route.recipient,
                    page: Pagination::default(),
                },
            )
            .await
            .unwrap()
            .items
    }
    async fn sql(&self) -> SqliteConnection {
        SqliteConnection::connect_with(
            &SqliteConnectOptions::new().filename(self.dir.path().join("state.sqlite")),
        )
        .await
        .unwrap()
    }
}
fn success() -> Completion {
    Completion::Succeeded {
        summary: "界".repeat(100),
        artifacts: vec![],
        changes: vec![],
        changes_complete: false,
    }
}

#[tokio::test]
async fn recipient_provisioning_is_owner_scoped_and_never_restores_revoked_grants() {
    let f = Fixture::new().await;
    let recipient = bridge_store::setup::MailboxService {
        id: ServiceId::new(),
        name: "New results mailbox".into(),
    };
    assert!(
        f.store
            .add_mailbox_recipient(PrincipalId::new(), f.route.workspace_id, &recipient, 0)
            .await
            .is_err()
    );
    assert!(
        f.store
            .service(f.owner, recipient.id)
            .await
            .unwrap()
            .is_none()
    );
    f.store
        .add_mailbox_recipient(f.owner, f.route.workspace_id, &recipient, 0)
        .await
        .unwrap();
    for p in [Permission::Read, Permission::Message] {
        f.store
            .check_workspace_grant(f.owner, recipient.id, f.route.workspace_id, p)
            .await
            .unwrap();
    }
    for p in [Permission::Execute, Permission::Artifact] {
        assert!(
            f.store
                .check_workspace_grant(f.owner, recipient.id, f.route.workspace_id, p)
                .await
                .is_err()
        );
    }
    f.store
        .set_workspace_grant(
            f.owner,
            f.route.workspace_id,
            recipient.id,
            Permission::Read,
            false,
            1,
        )
        .await
        .unwrap();
    assert!(
        f.store
            .add_mailbox_recipient(f.owner, f.route.workspace_id, &recipient, 2)
            .await
            .is_err()
    );
    assert!(
        f.store
            .check_workspace_grant(
                f.owner,
                recipient.id,
                f.route.workspace_id,
                Permission::Read
            )
            .await
            .is_err()
    );
}

#[tokio::test]
async fn task_and_publication_commits_are_atomic_and_restart_concurrency_does_not_duplicate() {
    let mut f = Fixture::new().await;
    f.done().await; // Subscription never backfills older tasks.
    f.subscribe().await;
    let d = f.running().await;
    let mut db = f.sql().await;
    sqlx::query("CREATE TRIGGER fail_outbox BEFORE INSERT ON project_updates BEGIN SELECT RAISE(ABORT,'fixture'); END").execute(&mut db).await.unwrap();
    assert!(
        f.store
            .complete(
                f.owner,
                d.task.receipt.task_id,
                &d.token,
                "turn",
                success(),
                3
            )
            .await
            .is_err()
    );
    assert_eq!(
        f.store
            .task(f.owner, d.task.receipt.task_id)
            .await
            .unwrap()
            .unwrap()
            .receipt
            .state,
        TaskState::Running
    );
    sqlx::query("DROP TRIGGER fail_outbox")
        .execute(&mut db)
        .await
        .unwrap();
    f.store
        .complete(
            f.owner,
            d.task.receipt.task_id,
            &d.token,
            "turn",
            success(),
            3,
        )
        .await
        .unwrap();
    sqlx::query("CREATE TRIGGER fail_receipt BEFORE UPDATE OF status ON project_updates WHEN NEW.status='published' BEGIN SELECT RAISE(ABORT,'fixture'); END").execute(&mut db).await.unwrap();
    assert!(
        f.store
            .publish_project_update(
                f.owner,
                f.route.workspace_id,
                f.route.source_service,
                4,
                MailboxLimits::default()
            )
            .await
            .is_err()
    );
    assert!(f.messages().await.is_empty()); // Mailbox insertion rolled back with its receipt.
    assert_eq!(
        f.store
            .project_updates(f.owner, "project", 0, 10)
            .await
            .unwrap()
            .pending,
        1
    );
    sqlx::query("DROP TRIGGER fail_receipt")
        .execute(&mut db)
        .await
        .unwrap();
    db.close().await.unwrap();
    f.store.close().await;
    f.store = Store::open(&f.dir.path().join("state.sqlite"))
        .await
        .unwrap();
    let second = Store::open(&f.dir.path().join("state.sqlite"))
        .await
        .unwrap();
    let (a, b) = tokio::join!(
        f.store.publish_project_update(
            f.owner,
            f.route.workspace_id,
            f.route.source_service,
            5,
            MailboxLimits::default()
        ),
        second.publish_project_update(
            f.owner,
            f.route.workspace_id,
            f.route.source_service,
            5,
            MailboxLimits::default()
        )
    );
    assert_eq!(
        usize::from(a.unwrap().is_some()) + usize::from(b.unwrap().is_some()),
        1
    );
    let messages = f.messages().await;
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].task_id, Some(d.task.receipt.task_id));
    assert_eq!(messages[0].session_id, Some(d.task.receipt.session_id));
    assert_eq!(messages[0].sender_service, None); // Bridge/owner publication is not native authorship.
    let text = serde_json::to_string(&messages[0]).unwrap();
    assert!(text.contains("summary truncated"));
    assert!(!text.contains("PRIVATE PROMPT"));
    second.close().await;
    f.store.close().await;
    f.store = Store::open(&f.dir.path().join("state.sqlite"))
        .await
        .unwrap();
    assert!(f.publish(6, 1000).await.is_none());
    assert_eq!(f.messages().await[0].id, messages[0].id);
}

#[tokio::test]
async fn terminal_paths_publish_but_uncertain_outcomes_do_not() {
    let f = Fixture::new().await;
    f.subscribe().await;
    let cancelled = f.queue().await;
    f.store
        .request_cancellation(f.owner, cancelled.task_id, 1)
        .await
        .unwrap();
    let expired = f.queue().await;
    f.store.expire_tasks(30_001).await.unwrap();
    assert_eq!(
        f.store
            .task(f.owner, expired.task_id)
            .await
            .unwrap()
            .unwrap()
            .receipt
            .state,
        TaskState::TimedOut
    );
    let failed = f.running().await;
    f.store
        .complete(
            f.owner,
            failed.task.receipt.task_id,
            &failed.token,
            "turn",
            Completion::Failed {
                error: BridgeError::new(ErrorCode::AdapterUnavailable, "fixture failure"),
            },
            3,
        )
        .await
        .unwrap();
    let interrupted = f.running().await;
    f.store
        .request_cancellation(f.owner, interrupted.task.receipt.task_id, 3)
        .await
        .unwrap();
    f.store
        .complete(
            f.owner,
            interrupted.task.receipt.task_id,
            &interrupted.token,
            "turn",
            Completion::Interrupted,
            4,
        )
        .await
        .unwrap();
    let unknown = f.running().await;
    f.store
        .mark_outcome_unknown(f.owner, unknown.task.receipt.task_id, &unknown.token, 3)
        .await
        .unwrap();
    assert_eq!(
        f.store
            .project_updates(f.owner, "project", 0, 50)
            .await
            .unwrap()
            .pending,
        4
    );
    f.store
        .reconcile_terminal(f.owner, unknown.task.receipt.task_id, "turn", success(), 4)
        .await
        .unwrap();
    let review = f.running().await;
    let connection = f
        .store
        .open_review_connection(f.owner, review.task.receipt.task_id, &review.token, 3)
        .await
        .unwrap();
    f.store
        .complete_review_turn(&connection, "turn", success(), 4)
        .await
        .unwrap();
    let deadline = f.running().await;
    f.store.expire_tasks(30_001).await.unwrap();
    f.store
        .complete(
            f.owner,
            deadline.task.receipt.task_id,
            &deadline.token,
            "turn",
            Completion::Interrupted,
            30_002,
        )
        .await
        .unwrap();
    let revoked = f.queue().await;
    f.store
        .set_workspace_grant(
            f.owner,
            f.route.workspace_id,
            f.route.source_service,
            Permission::Execute,
            false,
            3,
        )
        .await
        .unwrap();
    assert!(
        f.store
            .claim_task(f.owner, revoked.task_id, 4, TaskLimits::default())
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        f.store
            .task(f.owner, revoked.task_id)
            .await
            .unwrap()
            .unwrap()
            .receipt
            .state,
        TaskState::Failed
    );
    let mut count = 0;
    while let Some(update) = f.publish(40_000, 1000).await {
        assert_eq!(update.status, "published");
        count += 1;
    }
    assert_eq!(count, 8);
    assert_eq!(f.messages().await.len(), 8);
    let page = f
        .store
        .project_updates(f.owner, "project", 0, 2)
        .await
        .unwrap();
    assert_eq!(page.items.len(), 2);
    assert!(page.next_cursor.is_some());
    assert_eq!(page.published, 8);
    assert!(
        f.store
            .project_updates(PrincipalId::new(), "project", 0, 50)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn quota_retries_are_bounded_and_disable_and_revocation_stop_publication() {
    let f = Fixture::new().await;
    f.subscribe().await;
    f.done().await;
    f.publish(4, 1).await.unwrap(); // Fill the one-message mailbox.
    f.done().await;
    let first = f.publish(5, 1).await.unwrap();
    assert_eq!(first.status, "pending");
    assert_eq!(first.attempts, 1);
    assert!(f.publish(104, 1).await.is_none());
    let second = f.publish(105, 1).await.unwrap();
    assert_eq!(second.status, "stopped");
    assert_eq!(second.attempts, 2);
    assert_eq!(second.reason.as_deref(), Some("mailbox_full"));
    f.done().await;
    f.store
        .set_workspace_grant(
            f.owner,
            f.route.workspace_id,
            f.route.recipient,
            Permission::Message,
            false,
            6,
        )
        .await
        .unwrap();
    assert_eq!(
        f.publish(106, 1000).await.unwrap().reason.as_deref(),
        Some("permission_denied")
    );
    f.store
        .set_workspace_grant(
            f.owner,
            f.route.workspace_id,
            f.route.recipient,
            Permission::Message,
            true,
            7,
        )
        .await
        .unwrap();
    f.done().await;
    f.store
        .set_workspace_grant(
            f.owner,
            f.route.workspace_id,
            f.route.source_service,
            Permission::Read,
            false,
            8,
        )
        .await
        .unwrap();
    assert_eq!(f.publish(107, 1000).await.unwrap().status, "stopped");
    f.store
        .set_workspace_grant(
            f.owner,
            f.route.workspace_id,
            f.route.source_service,
            Permission::Read,
            true,
            9,
        )
        .await
        .unwrap();
    f.done().await;
    assert!(
        f.store
            .disable_project_subscription(f.owner, "project", 10)
            .await
            .unwrap()
    );
    assert!(
        !f.store
            .configure_project_subscription(f.owner, &f.route, 11)
            .await
            .unwrap()
    ); // Configuration retry never restores disabled routing.
    f.done().await;
    assert!(f.publish(1000, 1000).await.is_none());
    let status = f
        .store
        .project_updates(f.owner, "project", 0, 50)
        .await
        .unwrap();
    assert!(!status.enabled);
    assert_eq!(status.pending, 0);
    assert_eq!(status.published, 1);
    assert_eq!(status.stopped, 4);
    assert_eq!(f.messages().await.len(), 1);
    let mut changed = f.route.clone();
    changed.recipient = ServiceId::new();
    assert!(
        f.store
            .configure_project_subscription(f.owner, &changed, 12)
            .await
            .is_err()
    );
    assert!(
        f.store
            .configure_project_subscription(PrincipalId::new(), &f.route, 12)
            .await
            .is_err()
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn artifact_grants_are_rechecked_and_later_capture_does_not_rewrite_snapshot() {
    let f = Fixture::new().await;
    f.subscribe().await;
    let d = f.running().await;
    std::fs::write(f.dir.path().join("result.txt"), "snapshot").unwrap();
    let artifact = f
        .store
        .capture_artifact(
            f.owner,
            d.task.receipt.task_id,
            std::path::Path::new("result.txt"),
            3,
        )
        .await
        .unwrap();
    f.store
        .complete(
            f.owner,
            d.task.receipt.task_id,
            &d.token,
            "turn",
            Completion::Succeeded {
                summary: "done".into(),
                artifacts: vec![artifact.id],
                changes: vec![],
                changes_complete: false,
            },
            4,
        )
        .await
        .unwrap();
    f.store
        .set_workspace_grant(
            f.owner,
            f.route.workspace_id,
            f.route.recipient,
            Permission::Artifact,
            false,
            5,
        )
        .await
        .unwrap();
    assert_eq!(f.publish(6, 1000).await.unwrap().status, "stopped");
    assert!(f.messages().await.is_empty());
    f.store
        .set_workspace_grant(
            f.owner,
            f.route.workspace_id,
            f.route.recipient,
            Permission::Artifact,
            true,
            7,
        )
        .await
        .unwrap();
    let task = f.done().await;
    f.store
        .capture_completed_artifact(f.owner, task, std::path::Path::new("result.txt"), 8)
        .await
        .unwrap();
    f.publish(9, 1000).await.unwrap();
    assert!(f.messages().await[0].artifacts.is_empty()); // Hook snapshots completion, not mutable later exports.
}
