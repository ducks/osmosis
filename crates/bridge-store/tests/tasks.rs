mod common;
use bridge_core::workspace::{Permission, WorkspaceRoot};
use bridge_protocol::{requests::*, *};
use bridge_store::{Store, StoreError, tasks::*};
use common::private_temp;
use sqlx::{
    Connection, Row,
    sqlite::{SqliteConnectOptions, SqliteConnection},
};

fn submission(session: SessionId, key: &str, timeout_seconds: u32) -> TaskSubmission {
    TaskSubmission::Delegate(DelegateTask {
        session_id: session,
        idempotency_key: key.into(),
        timeout_seconds,
        context: ContextBundle {
            schema_version: 1,
            id: BundleId::new(),
            parent: None,
            title: "Fixture".into(),
            objective: "SENSITIVE PROMPT MUST NOT ENTER AUDIT".into(),
            reference_material: vec![],
            constraints: vec![],
            decisions: vec![],
            open_questions: vec![],
            acceptance_criteria: vec![],
            provenance: vec![],
            artifacts: vec![],
        },
    })
}
async fn session(store: &Store, owner: PrincipalId) -> SessionId {
    let service = Service {
        id: ServiceId::new(),
        owner,
        name: "fixture".into(),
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
    let workspace_dir = private_temp();
    let root = WorkspaceRoot::open(workspace_dir.path()).unwrap();
    store
        .configure_workspace(owner, session.workspace_id, &root, 0)
        .await
        .unwrap();
    for permission in [Permission::Read, Permission::Execute] {
        store
            .set_workspace_grant(owner, session.workspace_id, service.id, permission, true, 0)
            .await
            .unwrap();
    }
    store
        .map_session(owner, &session, "native-session")
        .await
        .unwrap();
    session.id
}
fn code(error: StoreError) -> ErrorCode {
    match error {
        StoreError::Task(error) => error.code,
        other => panic!("Expected task error, received {other}"),
    }
}
fn success() -> Completion {
    Completion::Succeeded {
        summary: "done".into(),
        artifacts: vec![],
        changes: vec!["fixture.rs".into()],
        changes_complete: true,
    }
}

#[tokio::test]
async fn concurrent_idempotent_submission_is_atomic_across_connections() {
    let temp = private_temp();
    let path = temp.path().join("state.sqlite");
    let first = Store::open(&path).await.unwrap();
    let second = Store::open(&path).await.unwrap();
    let owner = PrincipalId::new();
    let sid = session(&first, owner).await;
    let request = submission(sid, "one", 30);
    let (a, b) = tokio::join!(
        first.enqueue_authorized(owner, &request, 0, TaskLimits::default()),
        second.enqueue_authorized(owner, &request, 0, TaskLimits::default())
    );
    let a = a.unwrap();
    let b = b.unwrap();
    assert_eq!(a.task_id, b.task_id);
    assert_eq!(
        first
            .task_audit(owner, a.task_id, 0, 100)
            .await
            .unwrap()
            .len(),
        1
    );
    let mut changed = request.clone();
    if let TaskSubmission::Delegate(r) = &mut changed {
        r.context.objective = "Different request".into();
    }
    assert_eq!(
        code(
            first
                .enqueue_authorized(owner, &changed, 0, TaskLimits::default())
                .await
                .unwrap_err()
        ),
        ErrorCode::IdempotencyConflict
    );
    let task = first.task(owner, a.task_id).await.unwrap().unwrap();
    assert_eq!(task.deadline_ms, 30_000);
    let retry = first
        .enqueue_authorized(owner, &request, 1000, TaskLimits::default())
        .await
        .unwrap();
    assert_eq!(retry.task_id, a.task_id);
    assert_eq!(
        first
            .task(owner, a.task_id)
            .await
            .unwrap()
            .unwrap()
            .deadline_ms,
        30_000
    );
    first.close().await;
    second.close().await;
}
#[tokio::test]
async fn ownership_and_session_reservation_apply_to_every_mutation() {
    let temp = private_temp();
    let store = Store::open(&temp.path().join("state.sqlite"))
        .await
        .unwrap();
    let owner = PrincipalId::new();
    let other = PrincipalId::new();
    let sid = session(&store, owner).await;
    let request = submission(sid, "one", 30);
    assert!(matches!(
        store
            .enqueue_authorized(other, &request, 0, TaskLimits::default())
            .await,
        Err(StoreError::Denied)
    ));
    let receipt = store
        .enqueue_authorized(owner, &request, 0, TaskLimits::default())
        .await
        .unwrap();
    assert_eq!(
        code(
            store
                .enqueue_authorized(owner, &submission(sid, "two", 30), 0, TaskLimits::default())
                .await
                .unwrap_err()
        ),
        ErrorCode::SessionBusy
    );
    assert!(store.task(other, receipt.task_id).await.unwrap().is_none());
    assert!(
        store
            .task_audit(other, receipt.task_id, 0, 100)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        store.request_cancellation(other, receipt.task_id, 0).await,
        Err(StoreError::Denied)
    ));
    let dispatch = store
        .claim_next(1, TaskLimits::default())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        store
            .acknowledge_dispatch(other, receipt.task_id, &dispatch.token, "turn", 2)
            .await,
        Err(StoreError::Denied)
    ));
    store.close().await;
}
#[tokio::test]
async fn global_capacity_queue_limits_and_claim_races_are_enforced() {
    let temp = private_temp();
    let path = temp.path().join("state.sqlite");
    let a = Store::open(&path).await.unwrap();
    let b = Store::open(&path).await.unwrap();
    let owner = PrincipalId::new();
    let limits = TaskLimits {
        queued: 1,
        executing: 1,
    };
    let first = session(&a, owner).await;
    let second = session(&a, owner).await;
    a.enqueue_authorized(owner, &submission(first, "first", 30), 0, limits)
        .await
        .unwrap();
    assert_eq!(
        code(
            a.enqueue_authorized(owner, &submission(second, "second", 30), 0, limits)
                .await
                .unwrap_err()
        ),
        ErrorCode::QueueFull
    );
    let (one, two) = tokio::join!(a.claim_next(1, limits), b.claim_next(1, limits));
    let one = one.unwrap();
    let two = two.unwrap();
    assert_eq!(usize::from(one.is_some()) + usize::from(two.is_some()), 1);
    let dispatch = one.or(two).unwrap();
    a.enqueue_authorized(owner, &submission(second, "second", 30), 2, limits)
        .await
        .unwrap();
    assert!(a.claim_next(3, limits).await.unwrap().is_none());
    a.mark_outcome_unknown(owner, dispatch.task.receipt.task_id, &dispatch.token, 4)
        .await
        .unwrap();
    assert!(a.claim_next(5, limits).await.unwrap().is_none());
    a.close().await;
    b.close().await;
}
#[tokio::test]
async fn restart_retains_results_and_fences_ambiguous_dispatch_without_replay() {
    let temp = private_temp();
    let path = temp.path().join("state.sqlite");
    let store = Store::open(&path).await.unwrap();
    let owner = PrincipalId::new();
    let sid = session(&store, owner).await;
    let request = submission(sid, "one", 30);
    let receipt = store
        .enqueue_authorized(owner, &request, 0, TaskLimits::default())
        .await
        .unwrap();
    let dispatch = store
        .claim_next(1, TaskLimits::default())
        .await
        .unwrap()
        .unwrap();
    // Simulate external acceptance followed by a crash before its acknowledgement commits.
    store.close().await;
    let store = Store::open(&path).await.unwrap();
    assert_eq!(store.recover_inflight(2).await.unwrap(), 1);
    assert_eq!(store.recover_inflight(3).await.unwrap(), 0);
    assert_eq!(
        store
            .task(owner, receipt.task_id)
            .await
            .unwrap()
            .unwrap()
            .receipt
            .state,
        TaskState::Reconciling
    );
    assert_eq!(
        code(
            store
                .acknowledge_dispatch(
                    owner,
                    receipt.task_id,
                    &dispatch.token,
                    "accepted-native-turn",
                    4
                )
                .await
                .unwrap_err()
        ),
        ErrorCode::StaleDispatch
    );
    assert!(
        store
            .claim_next(4, TaskLimits::default())
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store
            .enqueue_authorized(owner, &request, 5, TaskLimits::default())
            .await
            .unwrap()
            .state,
        TaskState::Reconciling
    );
    assert_eq!(
        code(
            store
                .enqueue_authorized(owner, &submission(sid, "new", 30), 5, TaskLimits::default())
                .await
                .unwrap_err()
        ),
        ErrorCode::SessionBusy
    );
    store.close().await;
}
#[tokio::test]
async fn terminal_evidence_is_turn_bound_durable_and_followups_preserve_lineage() {
    let temp = private_temp();
    let path = temp.path().join("state.sqlite");
    let store = Store::open(&path).await.unwrap();
    let owner = PrincipalId::new();
    let sid = session(&store, owner).await;
    let request = submission(sid, "one", 30);
    let receipt = store
        .enqueue_authorized(owner, &request, 0, TaskLimits::default())
        .await
        .unwrap();
    let dispatch = store
        .claim_next(1, TaskLimits::default())
        .await
        .unwrap()
        .unwrap();
    store
        .acknowledge_dispatch(owner, receipt.task_id, &dispatch.token, "turn", 2)
        .await
        .unwrap();
    store
        .acknowledge_dispatch(owner, receipt.task_id, &dispatch.token, "turn", 3)
        .await
        .unwrap();
    assert_eq!(
        code(
            store
                .complete(
                    owner,
                    receipt.task_id,
                    &dispatch.token,
                    "wrong-turn",
                    success(),
                    4
                )
                .await
                .unwrap_err()
        ),
        ErrorCode::InvalidRequest
    );
    store
        .complete(
            owner,
            receipt.task_id,
            &dispatch.token,
            "turn",
            success(),
            4,
        )
        .await
        .unwrap();
    assert_eq!(
        code(
            store
                .complete(
                    owner,
                    receipt.task_id,
                    &dispatch.token,
                    "turn",
                    success(),
                    5
                )
                .await
                .unwrap_err()
        ),
        ErrorCode::StaleDispatch
    );
    store.close().await;
    let store = Store::open(&path).await.unwrap();
    assert_eq!(store.recover_inflight(6).await.unwrap(), 0);
    let done = store.task(owner, receipt.task_id).await.unwrap().unwrap();
    assert_eq!(done.receipt.state, TaskState::Succeeded);
    assert!(matches!(done.result, Some(TaskResult::Complete { summary, .. }) if summary == "done"));
    assert_eq!(
        store
            .enqueue_authorized(owner, &request, 7, TaskLimits::default())
            .await
            .unwrap()
            .task_id,
        receipt.task_id
    );
    let TaskSubmission::Delegate(original) = request else {
        unreachable!()
    };
    let mut followup = ResumeSession {
        session_id: sid,
        parent_task_id: receipt.task_id,
        context: original.context,
        idempotency_key: "followup".into(),
        timeout_seconds: 30,
    };
    followup.parent_task_id = TaskId::new();
    assert!(matches!(
        store
            .enqueue_authorized(
                owner,
                &TaskSubmission::Resume(followup.clone()),
                8,
                TaskLimits::default()
            )
            .await,
        Err(StoreError::Denied)
    ));
    followup.parent_task_id = receipt.task_id;
    let next = store
        .enqueue_authorized(
            owner,
            &TaskSubmission::Resume(followup),
            8,
            TaskLimits::default(),
        )
        .await
        .unwrap();
    assert_eq!(next.session_id, sid);
    assert_ne!(next.task_id, receipt.task_id);
    let audit = store
        .task_audit(owner, receipt.task_id, 0, 2)
        .await
        .unwrap();
    assert_eq!(audit.len(), 2);
    let rest = store
        .task_audit(owner, receipt.task_id, audit[1].sequence, 100)
        .await
        .unwrap();
    assert_eq!(rest.len(), 2); // acknowledgement and terminal event, no duplicate acknowledgement event.
    assert!(!format!("{audit:?}{rest:?}").contains("SENSITIVE"));
    store.close().await;
}
#[tokio::test]
async fn deadlines_include_queue_and_approval_wait_without_false_termination() {
    let temp = private_temp();
    let store = Store::open(&temp.path().join("state.sqlite"))
        .await
        .unwrap();
    let owner = PrincipalId::new();
    let a = session(&store, owner).await;
    let queued = store
        .enqueue_authorized(
            owner,
            &submission(a, "queued", 1),
            100,
            TaskLimits::default(),
        )
        .await
        .unwrap();
    assert_eq!(store.expire_tasks(1100).await.unwrap(), 1);
    assert_eq!(
        store
            .task(owner, queued.task_id)
            .await
            .unwrap()
            .unwrap()
            .receipt
            .state,
        TaskState::TimedOut
    );
    assert!(
        store
            .claim_next(1100, TaskLimits::default())
            .await
            .unwrap()
            .is_none()
    );
    let receipt = store
        .enqueue_authorized(
            owner,
            &submission(a, "running", 1),
            2000,
            TaskLimits::default(),
        )
        .await
        .unwrap();
    let dispatch = store
        .claim_next(2001, TaskLimits::default())
        .await
        .unwrap()
        .unwrap();
    store
        .acknowledge_dispatch(owner, receipt.task_id, &dispatch.token, "turn", 2002)
        .await
        .unwrap();
    store
        .set_approval_wait(owner, receipt.task_id, &dispatch.token, true, 2003)
        .await
        .unwrap();
    assert_eq!(store.expire_tasks(3000).await.unwrap(), 1);
    assert_eq!(store.expire_tasks(3001).await.unwrap(), 0);
    let pending = store.task(owner, receipt.task_id).await.unwrap().unwrap();
    assert_eq!(pending.receipt.state, TaskState::WaitingForApproval);
    assert_eq!(pending.cancellation, Some(CancellationReason::Deadline));
    assert!(pending.result.is_none());
    assert_eq!(
        code(
            store
                .set_approval_wait(owner, receipt.task_id, &dispatch.token, false, 3002)
                .await
                .unwrap_err()
        ),
        ErrorCode::InvalidTransition
    );
    store
        .complete(
            owner,
            receipt.task_id,
            &dispatch.token,
            "turn",
            Completion::Interrupted,
            3003,
        )
        .await
        .unwrap();
    assert_eq!(
        store
            .task(owner, receipt.task_id)
            .await
            .unwrap()
            .unwrap()
            .receipt
            .state,
        TaskState::TimedOut
    );
    store.close().await;
}
#[tokio::test]
async fn cancellation_during_dispatch_is_intent_and_completion_wins_with_evidence() {
    let temp = private_temp();
    let path = temp.path().join("state.sqlite");
    let a = Store::open(&path).await.unwrap();
    let b = Store::open(&path).await.unwrap();
    let owner = PrincipalId::new();
    let sid = session(&a, owner).await;
    let queued = a
        .enqueue_authorized(
            owner,
            &submission(sid, "queued", 30),
            0,
            TaskLimits::default(),
        )
        .await
        .unwrap();
    a.request_cancellation(owner, queued.task_id, 1)
        .await
        .unwrap();
    assert_eq!(
        a.task(owner, queued.task_id)
            .await
            .unwrap()
            .unwrap()
            .receipt
            .state,
        TaskState::Cancelled
    );
    assert!(
        a.claim_next(2, TaskLimits::default())
            .await
            .unwrap()
            .is_none()
    );
    let receipt = a
        .enqueue_authorized(
            owner,
            &submission(sid, "running", 30),
            3,
            TaskLimits::default(),
        )
        .await
        .unwrap();
    let dispatch = a
        .claim_next(4, TaskLimits::default())
        .await
        .unwrap()
        .unwrap();
    a.request_cancellation(owner, receipt.task_id, 5)
        .await
        .unwrap();
    assert_eq!(
        a.task(owner, receipt.task_id)
            .await
            .unwrap()
            .unwrap()
            .receipt
            .state,
        TaskState::Dispatching
    );
    a.acknowledge_dispatch(owner, receipt.task_id, &dispatch.token, "turn", 6)
        .await
        .unwrap();
    let (cancel, complete) = tokio::join!(
        a.request_cancellation(owner, receipt.task_id, 7),
        b.complete(
            owner,
            receipt.task_id,
            &dispatch.token,
            "turn",
            success(),
            7
        )
    );
    cancel.unwrap();
    complete.unwrap();
    assert_eq!(
        a.task(owner, receipt.task_id)
            .await
            .unwrap()
            .unwrap()
            .receipt
            .state,
        TaskState::Succeeded
    );
    assert!(
        !a.request_cancellation(owner, receipt.task_id, 8)
            .await
            .unwrap()
            .cancellation_requested
    );
    a.close().await;
    b.close().await;
}
#[tokio::test]
async fn unfinished_native_completion_is_reconciled_not_replayed() {
    let temp = private_temp();
    let path = temp.path().join("state.sqlite");
    let store = Store::open(&path).await.unwrap();
    let owner = PrincipalId::new();
    let sid = session(&store, owner).await;
    let receipt = store
        .enqueue_authorized(owner, &submission(sid, "one", 30), 0, TaskLimits::default())
        .await
        .unwrap();
    let dispatch = store
        .claim_next(1, TaskLimits::default())
        .await
        .unwrap()
        .unwrap();
    store
        .acknowledge_dispatch(owner, receipt.task_id, &dispatch.token, "turn", 2)
        .await
        .unwrap();
    // Native terminal event arrives, then the process exits before result commit.
    store.close().await;
    let store = Store::open(&path).await.unwrap();
    store.recover_inflight(3).await.unwrap();
    let task = store.task(owner, receipt.task_id).await.unwrap().unwrap();
    assert_eq!(task.native_turn_id.as_deref(), Some("turn"));
    assert_eq!(task.receipt.state, TaskState::Reconciling);
    assert!(task.result.is_none());
    assert!(
        store
            .claim_next(4, TaskLimits::default())
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        code(
            store
                .complete(
                    owner,
                    receipt.task_id,
                    &dispatch.token,
                    "turn",
                    success(),
                    5
                )
                .await
                .unwrap_err()
        ),
        ErrorCode::StaleDispatch
    );
    store.close().await;
}
#[tokio::test]
async fn queued_work_survives_restart_before_dispatch() {
    let temp = private_temp();
    let path = temp.path().join("state.sqlite");
    let store = Store::open(&path).await.unwrap();
    let owner = PrincipalId::new();
    let sid = session(&store, owner).await;
    let receipt = store
        .enqueue_authorized(owner, &submission(sid, "one", 30), 0, TaskLimits::default())
        .await
        .unwrap();
    store.close().await;
    let store = Store::open(&path).await.unwrap();
    assert_eq!(store.recover_inflight(1).await.unwrap(), 0);
    assert_eq!(
        store
            .claim_next(2, TaskLimits::default())
            .await
            .unwrap()
            .unwrap()
            .task
            .receipt
            .task_id,
        receipt.task_id
    );
    store.close().await;
}
#[tokio::test]
async fn migrations_upgrade_registry_and_rollback_a_failed_migration() {
    let temp = private_temp();
    let path = temp.path().join("state.sqlite");
    let old = temp.path().join("old");
    std::fs::create_dir(&old).unwrap();
    std::fs::write(
        old.join("0001_registry.sql"),
        include_str!("../migrations/0001_registry.sql"),
    )
    .unwrap();
    let options = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true);
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    sqlx::migrate::Migrator::new(old.as_path())
        .await
        .unwrap()
        .run(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();
    let store = Store::open(&path).await.unwrap();
    let owner = PrincipalId::new();
    let sid = session(&store, owner).await;
    let receipt = store
        .enqueue_authorized(owner, &submission(sid, "one", 30), 0, TaskLimits::default())
        .await
        .unwrap();
    store.close().await;
    std::fs::write(
        old.join("0002_tasks.sql"),
        include_str!("../migrations/0002_tasks.sql"),
    )
    .unwrap();
    std::fs::write(
        old.join("0009_failure.sql"),
        "CREATE TABLE must_rollback(id TEXT); INSERT INTO missing_table VALUES (1);",
    )
    .unwrap();
    std::fs::write(
        old.join("0003_permissions_artifacts.sql"),
        include_str!("../migrations/0003_permissions_artifacts.sql"),
    )
    .unwrap();
    std::fs::write(
        old.join("0004_messages.sql"),
        include_str!("../migrations/0004_messages.sql"),
    )
    .unwrap();
    std::fs::write(
        old.join("0005_credentials.sql"),
        include_str!("../migrations/0005_credentials.sql"),
    )
    .unwrap();
    std::fs::write(
        old.join("0006_approvals.sql"),
        include_str!("../migrations/0006_approvals.sql"),
    )
    .unwrap();
    std::fs::write(
        old.join("0007_events.sql"),
        include_str!("../migrations/0007_events.sql"),
    )
    .unwrap();
    std::fs::write(
        old.join("0008_project_updates.sql"),
        include_str!("../migrations/0008_project_updates.sql"),
    )
    .unwrap();
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    assert!(
        sqlx::migrate::Migrator::new(old.as_path())
            .await
            .unwrap()
            .run(&mut conn)
            .await
            .is_err()
    );
    conn.close().await.unwrap();
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    let row =
        sqlx::query("SELECT COUNT(*) AS count FROM sqlite_master WHERE name = 'must_rollback'")
            .fetch_one(&mut conn)
            .await
            .unwrap();
    assert_eq!(row.get::<i64, _>("count"), 0);
    conn.close().await.unwrap();
    let store = Store::open(&path).await.unwrap();
    assert_eq!(
        store
            .task(owner, receipt.task_id)
            .await
            .unwrap()
            .unwrap()
            .receipt
            .state,
        TaskState::Queued
    );
    store.close().await;
}

#[tokio::test]
async fn reconciliation_requires_recorded_native_identity_and_releases_capacity_only_on_evidence() {
    let temp = private_temp();
    let store = Store::open(&temp.path().join("state.sqlite"))
        .await
        .unwrap();
    let owner = PrincipalId::new();
    let sid = session(&store, owner).await;
    let limits = TaskLimits {
        queued: 100,
        executing: 1,
    };
    let receipt = store
        .enqueue_authorized(owner, &submission(sid, "one", 30), 0, limits)
        .await
        .unwrap();
    let dispatch = store.claim_next(1, limits).await.unwrap().unwrap();
    store
        .acknowledge_dispatch(owner, receipt.task_id, &dispatch.token, "turn", 2)
        .await
        .unwrap();
    store
        .mark_outcome_unknown(owner, receipt.task_id, &dispatch.token, 3)
        .await
        .unwrap();
    assert_eq!(
        code(
            store
                .reconcile_terminal(owner, receipt.task_id, "wrong", success(), 4)
                .await
                .unwrap_err()
        ),
        ErrorCode::InvalidRequest
    );
    assert_eq!(
        store
            .task(owner, receipt.task_id)
            .await
            .unwrap()
            .unwrap()
            .receipt
            .state,
        TaskState::OutcomeUnknown
    );
    assert!(matches!(
        store
            .reconcile_terminal(PrincipalId::new(), receipt.task_id, "turn", success(), 4)
            .await,
        Err(StoreError::Denied)
    ));
    store
        .reconcile_terminal(owner, receipt.task_id, "turn", success(), 5)
        .await
        .unwrap();
    assert_eq!(
        store
            .task(owner, receipt.task_id)
            .await
            .unwrap()
            .unwrap()
            .receipt
            .state,
        TaskState::Succeeded
    );
    let second = store
        .enqueue_authorized(owner, &submission(sid, "two", 30), 6, limits)
        .await
        .unwrap();
    store.claim_next(7, limits).await.unwrap().unwrap();
    store.recover_inflight(8).await.unwrap();
    assert_eq!(
        code(
            store
                .reconcile_terminal(owner, second.task_id, "guessed-turn", success(), 9)
                .await
                .unwrap_err()
        ),
        ErrorCode::InvalidRequest
    );
    assert_eq!(
        store
            .task(owner, second.task_id)
            .await
            .unwrap()
            .unwrap()
            .receipt
            .state,
        TaskState::Reconciling
    );
    assert!(store.claim_next(10, limits).await.unwrap().is_none());
    store.close().await;
}

fn review_prompt(key: &str) -> bridge_protocol::approvals::ReviewPrompt {
    use bridge_protocol::approvals::*;
    ReviewPrompt {
        request_key: key.into(),
        native_session: "native-session".into(),
        native_turn: "turn".into(),
        native_item: "item".into(),
        preview: "SENSITIVE NATIVE REVIEW".into(),
        form: ReviewForm::Decisions {
            choices: vec![ApprovalDecision::AcceptOnce, ApprovalDecision::Cancel],
        },
    }
}

#[tokio::test]
async fn review_decisions_are_bound_consumed_once_and_withdrawn_by_native_resolution() {
    use bridge_protocol::approvals::ReviewResponse;
    let dir = private_temp();
    let path = dir.path().join("state.sqlite");
    let store = Store::open(&path).await.unwrap();
    let owner = PrincipalId::new();
    let sid = session(&store, owner).await;
    let task = store
        .enqueue_authorized(
            owner,
            &submission(sid, "review", 30),
            0,
            TaskLimits::default(),
        )
        .await
        .unwrap()
        .task_id;
    let dispatch = store
        .claim_next(1, TaskLimits::default())
        .await
        .unwrap()
        .unwrap();
    assert!(
        store
            .open_review_connection(owner, task, &dispatch.token, 2)
            .await
            .is_err()
    );
    store
        .acknowledge_dispatch(owner, task, &dispatch.token, "turn", 2)
        .await
        .unwrap();
    let connection = store
        .open_review_connection(owner, task, &dispatch.token, 3)
        .await
        .unwrap();
    let prompt = review_prompt("1");
    let id = store.enqueue_review(&connection, &prompt, 4).await.unwrap();
    assert_eq!(
        store.enqueue_review(&connection, &prompt, 5).await.unwrap(),
        id
    );
    let mut changed = prompt.clone();
    changed.preview.push('!');
    assert_eq!(
        code(
            store
                .enqueue_review(&connection, &changed, 5)
                .await
                .unwrap_err()
        ),
        ErrorCode::IdempotencyConflict
    );
    changed = review_prompt("2");
    changed.native_turn = "other".into();
    assert!(
        store
            .enqueue_review(&connection, &changed, 5)
            .await
            .is_err()
    );
    assert!(store.reviews(PrincipalId::new(), task, 5).await.is_err());
    let accept = ReviewResponse::Decision {
        decision: ApprovalDecision::AcceptOnce,
    };
    assert!(
        store
            .decide_review(PrincipalId::new(), id, &accept, 5)
            .await
            .is_err()
    );
    assert!(
        store
            .decide_review(
                owner,
                id,
                &ReviewResponse::Decision {
                    decision: ApprovalDecision::Decline
                },
                5
            )
            .await
            .is_err()
    );
    // A separate inspector connection can review without taking over runtime ownership.
    let inspector = Store::open(&path).await.unwrap();
    inspector
        .decide_review(owner, id, &accept, 6)
        .await
        .unwrap();
    assert!(store.decide_review(owner, id, &accept, 7).await.is_err());
    assert_eq!(
        store
            .take_review_response(&connection, id, 7)
            .await
            .unwrap(),
        Some(accept.clone())
    );
    assert!(
        store
            .take_review_response(&connection, id, 8)
            .await
            .unwrap()
            .is_none()
    );
    let withdrawn = store
        .enqueue_review(&connection, &review_prompt("2"), 9)
        .await
        .unwrap();
    store.resolve_review(&connection, "2", 10).await.unwrap();
    assert!(
        store
            .decide_review(owner, withdrawn, &accept, 11)
            .await
            .is_err()
    );
    assert!(
        store
            .take_review_response(&connection, withdrawn, 11)
            .await
            .unwrap()
            .is_none()
    );
    let old = store
        .enqueue_review(&connection, &review_prompt("3"), 12)
        .await
        .unwrap();
    store.decide_review(owner, old, &accept, 13).await.unwrap();
    let replacement = store
        .open_review_connection(owner, task, &dispatch.token, 14)
        .await
        .unwrap();
    assert!(
        store
            .take_review_response(&connection, old, 15)
            .await
            .is_err()
    );
    assert!(
        store
            .take_review_response(&replacement, old, 15)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .reviews(owner, task, 15)
            .await
            .unwrap()
            .iter()
            .any(|r| r.id == old && r.state == "invalidated")
    );
    let current = store
        .enqueue_review(&replacement, &review_prompt("3"), 16)
        .await
        .unwrap();
    assert_ne!(current, old);
    store
        .decide_review(owner, current, &accept, 17)
        .await
        .unwrap();
    store.recover_inflight(18).await.unwrap();
    assert!(
        store
            .take_review_response(&replacement, current, 19)
            .await
            .is_err()
    );
    assert!(
        store
            .reviews(owner, task, 19)
            .await
            .unwrap()
            .iter()
            .any(|r| r.id == current && r.state == "invalidated")
    );
    for event in store.task_audit(owner, task, 0, 100).await.unwrap() {
        assert!(!event.action.contains("SENSITIVE"));
    }
}

#[tokio::test]
async fn review_delivery_rechecks_cancellation_deadline_and_execution_grants() {
    use bridge_protocol::approvals::ReviewResponse;
    for scenario in ["cancel", "deadline", "revoke", "complete"] {
        let dir = private_temp();
        let path = dir.path().join("state.sqlite");
        let store = Store::open(&path).await.unwrap();
        let owner = PrincipalId::new();
        let sid = session(&store, owner).await;
        let task = store
            .enqueue_authorized(
                owner,
                &submission(sid, "review", 30),
                0,
                TaskLimits::default(),
            )
            .await
            .unwrap()
            .task_id;
        let dispatch = store
            .claim_next(1, TaskLimits::default())
            .await
            .unwrap()
            .unwrap();
        store
            .acknowledge_dispatch(owner, task, &dispatch.token, "turn", 2)
            .await
            .unwrap();
        let connection = store
            .open_review_connection(owner, task, &dispatch.token, 3)
            .await
            .unwrap();
        let id = store
            .enqueue_review(&connection, &review_prompt("1"), 4)
            .await
            .unwrap();
        let pending = store
            .enqueue_review(&connection, &review_prompt("2"), 4)
            .await
            .unwrap();
        let accept = ReviewResponse::Decision {
            decision: ApprovalDecision::AcceptOnce,
        };
        store.decide_review(owner, id, &accept, 5).await.unwrap();
        let now = match scenario {
            "cancel" => {
                store.request_cancellation(owner, task, 6).await.unwrap();
                7
            }
            "deadline" => 30_000,
            "complete" => {
                store
                    .complete(owner, task, &dispatch.token, "turn", success(), 6)
                    .await
                    .unwrap();
                7
            }
            "revoke" => {
                let mut conn =
                    SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
                        .await
                        .unwrap();
                let workspace: String =
                    sqlx::query_scalar("SELECT workspace_id FROM session_mappings WHERE id=?")
                        .bind(sid.to_string())
                        .fetch_one(&mut conn)
                        .await
                        .unwrap();
                conn.close().await.unwrap();
                store
                    .set_workspace_grant(
                        owner,
                        serde_json::from_value(serde_json::Value::String(workspace)).unwrap(),
                        dispatch.task.service_id,
                        Permission::Execute,
                        false,
                        6,
                    )
                    .await
                    .unwrap();
                7
            }
            _ => unreachable!(),
        };
        assert!(
            store
                .take_review_response(&connection, id, now)
                .await
                .is_err(),
            "{scenario}"
        );
        assert!(
            store
                .decide_review(owner, pending, &accept, now)
                .await
                .is_err(),
            "{scenario}"
        );
        assert!(
            store
                .reviews(owner, task, now)
                .await
                .unwrap()
                .iter()
                .all(|r| r.state == "invalidated"),
            "{scenario}"
        );
    }
}

#[tokio::test]
async fn runtime_lock_excludes_other_connections_and_target_claim_never_steals_work() {
    let dir = private_temp();
    let path = dir.path().join("state.sqlite");
    let first = Store::open(&path).await.unwrap();
    let second = Store::open(&path).await.unwrap();
    let guard = first.lock_runtime().unwrap();
    assert!(second.lock_runtime().is_err());
    drop(guard);
    let _guard = second.lock_runtime().unwrap();
    let owner = PrincipalId::new();
    let sid = session(&first, owner).await;
    let task = first
        .enqueue_authorized(
            owner,
            &submission(sid, "specific", 30),
            0,
            TaskLimits::default(),
        )
        .await
        .unwrap();
    assert!(
        first
            .claim_task(PrincipalId::new(), task.task_id, 1, TaskLimits::default())
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        first
            .claim_task(owner, TaskId::new(), 1, TaskLimits::default())
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        first
            .claim_task(owner, task.task_id, 1, TaskLimits::default())
            .await
            .unwrap()
            .unwrap()
            .task
            .receipt
            .task_id,
        task.task_id
    );
}
