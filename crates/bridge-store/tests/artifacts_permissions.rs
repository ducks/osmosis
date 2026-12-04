#![cfg(target_os = "linux")]
mod common;
use base64::{Engine, engine::general_purpose::STANDARD};
use bridge_core::workspace::{Permission, WorkspaceRoot};
use bridge_protocol::{requests::*, *};
use bridge_store::{
    Store, StoreError,
    tasks::{CancellationReason, TaskLimits},
};
use common::private_temp;
use sqlx::{
    Connection,
    sqlite::{SqliteConnectOptions, SqliteConnection},
};
use std::{fs, path::Path};
struct Fixture {
    temp: tempfile::TempDir,
    store: Store,
    owner: PrincipalId,
    service: ServiceId,
    session: Session,
}
impl Fixture {
    async fn new() -> Self {
        let temp = private_temp();
        fs::create_dir(temp.path().join("workspace")).unwrap();
        let store = Store::open(&temp.path().join("state.sqlite"))
            .await
            .unwrap();
        let owner = PrincipalId::new();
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
        let root = WorkspaceRoot::open(&temp.path().join("workspace")).unwrap();
        store
            .configure_workspace(owner, session.workspace_id, &root, 0)
            .await
            .unwrap();
        Self {
            temp,
            store,
            owner,
            service: service.id,
            session,
        }
    }
    async fn grant(&self, p: Permission, enabled: bool) {
        self.store
            .set_workspace_grant(
                self.owner,
                self.session.workspace_id,
                self.service,
                p,
                enabled,
                1,
            )
            .await
            .unwrap();
    }
    async fn prepare(&self) {
        self.grant(Permission::Execute, true).await;
        self.grant(Permission::Read, true).await;
        self.store
            .map_session(self.owner, &self.session, "native")
            .await
            .unwrap();
    }
    fn request(&self, key: &str) -> TaskSubmission {
        TaskSubmission::Delegate(DelegateTask {
            session_id: self.session.id,
            idempotency_key: key.into(),
            timeout_seconds: 30,
            context: ContextBundle {
                schema_version: 1,
                id: BundleId::new(),
                parent: None,
                title: "fixture".into(),
                objective: "test".into(),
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
    async fn submit(&self, key: &str) -> TaskReceipt {
        self.store
            .enqueue_authorized(self.owner, &self.request(key), 2, TaskLimits::default())
            .await
            .unwrap()
    }
}
#[tokio::test]
async fn grants_are_explicit_scoped_and_revoked_before_dispatch() {
    let f = Fixture::new().await;
    assert!(matches!(
        f.store.map_session(f.owner, &f.session, "native").await,
        Err(StoreError::Denied)
    ));
    f.grant(Permission::Read, true).await;
    assert!(matches!(
        f.store.map_session(f.owner, &f.session, "native").await,
        Err(StoreError::Denied)
    ));
    assert!(matches!(
        f.store
            .set_workspace_grant(
                PrincipalId::new(),
                f.session.workspace_id,
                f.service,
                Permission::Execute,
                true,
                0
            )
            .await,
        Err(StoreError::Denied)
    ));
    f.prepare().await;
    let task = f.submit("one").await;
    f.grant(Permission::Execute, false).await;
    assert!(matches!(
        f.store
            .enqueue_authorized(f.owner, &f.request("two"), 3, TaskLimits::default())
            .await,
        Err(StoreError::Denied)
    ));
    assert!(
        f.store
            .claim_next(4, TaskLimits::default())
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        f.store
            .task(f.owner, task.task_id)
            .await
            .unwrap()
            .unwrap()
            .receipt
            .state,
        TaskState::Failed
    );
    f.grant(Permission::Read, false).await;
    assert!(f.store.task(f.owner, task.task_id).await.unwrap().is_none());
    assert!(
        f.store
            .task_audit(f.owner, task.task_id, 0, 100)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        f.store
            .native_session(f.owner, f.session.id)
            .await
            .unwrap()
            .is_none()
    );
}
#[tokio::test]
async fn revoked_active_execution_records_intent_without_false_stop_or_approval() {
    let f = Fixture::new().await;
    f.prepare().await;
    let task = f.submit("one").await;
    let dispatch = f
        .store
        .claim_next(3, TaskLimits::default())
        .await
        .unwrap()
        .unwrap();
    f.store
        .acknowledge_dispatch(f.owner, task.task_id, &dispatch.token, "turn", 4)
        .await
        .unwrap();
    f.store
        .set_approval_wait(f.owner, task.task_id, &dispatch.token, true, 5)
        .await
        .unwrap();
    f.grant(Permission::Execute, false).await;
    let record = f.store.task(f.owner, task.task_id).await.unwrap().unwrap();
    assert_eq!(record.receipt.state, TaskState::WaitingForApproval);
    assert_eq!(record.cancellation, Some(CancellationReason::User));
    assert!(
        f.store
            .set_approval_wait(f.owner, task.task_id, &dispatch.token, false, 6)
            .await
            .is_err()
    );
}
#[tokio::test]
async fn snapshots_survive_source_changes_reopen_and_enforce_grants_per_read() {
    let f = Fixture::new().await;
    f.prepare().await;
    let task = f.submit("one").await;
    let source = f.temp.path().join("workspace/data");
    fs::write(&source, b"original").unwrap();
    assert!(matches!(
        f.store
            .capture_artifact(f.owner, task.task_id, Path::new("data"), 3)
            .await,
        Err(StoreError::Denied)
    ));
    f.grant(Permission::Artifact, true).await;
    let artifact = f
        .store
        .capture_artifact(f.owner, task.task_id, Path::new("data"), 3)
        .await
        .unwrap();
    fs::write(source, b"changed").unwrap();
    let request = GetArtifact {
        artifact_id: artifact.id,
        offset: 0,
        length: 3,
    };
    let first = f.store.get_artifact(f.owner, &request, 4).await.unwrap();
    assert_eq!(STANDARD.decode(first.base64).unwrap(), b"ori");
    assert_eq!(first.next_offset, Some(3));
    assert!(matches!(
        f.store.get_artifact(PrincipalId::new(), &request, 4).await,
        Err(StoreError::Denied)
    ));
    let mut request2 = request.clone();
    request2.offset = 3;
    request2.length = 100;
    let last = f.store.get_artifact(f.owner, &request2, 4).await.unwrap();
    assert_eq!(STANDARD.decode(last.base64).unwrap(), b"ginal");
    assert_eq!(last.next_offset, None);
    assert_eq!(
        f.store
            .list_artifacts(f.owner, task.task_id, None, 100)
            .await
            .unwrap()
            .len(),
        1
    );
    f.grant(Permission::Artifact, false).await;
    assert!(matches!(
        f.store.get_artifact(f.owner, &request, 5).await,
        Err(StoreError::Denied)
    ));
    assert!(matches!(
        f.store
            .list_artifacts(f.owner, task.task_id, None, 100)
            .await,
        Err(StoreError::Denied)
    ));
    f.grant(Permission::Artifact, true).await;
    let db = f.temp.path().join("state.sqlite");
    f.store.close().await;
    let store = Store::open(&db).await.unwrap();
    let full = store
        .get_artifact(
            f.owner,
            &GetArtifact {
                offset: 0,
                length: 100,
                ..request
            },
            6,
        )
        .await
        .unwrap();
    assert_eq!(STANDARD.decode(full.base64).unwrap(), b"original");
    assert_eq!(full.artifact.sha256, artifact.sha256);
}
#[tokio::test]
async fn replaced_root_and_forged_context_artifacts_are_rejected() {
    let f = Fixture::new().await;
    f.prepare().await;
    f.grant(Permission::Artifact, true).await;
    let mut invalid = f.request("invalid");
    if let TaskSubmission::Delegate(r) = &mut invalid {
        r.context.artifacts.push(ArtifactId::new());
    }
    assert!(matches!(
        f.store
            .enqueue_authorized(f.owner, &invalid, 2, TaskLimits::default())
            .await,
        Err(StoreError::Denied)
    ));
    let task = f.submit("one").await;
    fs::rename(
        f.temp.path().join("workspace"),
        f.temp.path().join("original"),
    )
    .unwrap();
    fs::create_dir(f.temp.path().join("workspace")).unwrap();
    fs::write(f.temp.path().join("workspace/data"), b"replacement").unwrap();
    assert!(matches!(
        f.store
            .capture_artifact(f.owner, task.task_id, Path::new("data"), 3)
            .await,
        Err(StoreError::Denied)
    ));
    assert!(
        f.store
            .list_artifacts(f.owner, task.task_id, None, 100)
            .await
            .unwrap()
            .is_empty()
    );
}
#[tokio::test]
async fn artifact_integrity_is_verified_and_read_ranges_are_bounded() {
    let f = Fixture::new().await;
    f.prepare().await;
    f.grant(Permission::Artifact, true).await;
    let task = f.submit("one").await;
    fs::write(f.temp.path().join("workspace/data"), b"original").unwrap();
    let artifact = f
        .store
        .capture_artifact(f.owner, task.task_id, Path::new("data"), 3)
        .await
        .unwrap();
    assert!(
        f.store
            .get_artifact(
                f.owner,
                &GetArtifact {
                    artifact_id: artifact.id,
                    offset: 9,
                    length: 1
                },
                4
            )
            .await
            .is_err()
    );
    assert!(
        f.store
            .get_artifact(
                f.owner,
                &GetArtifact {
                    artifact_id: artifact.id,
                    offset: 0,
                    length: MAX_ARTIFACT_CHUNK + 1
                },
                4
            )
            .await
            .is_err()
    );
    let mut conn = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(f.temp.path().join("state.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE artifacts SET bytes=? WHERE id=?")
        .bind(b"tampered".to_vec())
        .bind(artifact.id.to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();
    assert!(
        f.store
            .get_artifact(
                f.owner,
                &GetArtifact {
                    artifact_id: artifact.id,
                    offset: 0,
                    length: 100
                },
                5
            )
            .await
            .is_err()
    );
}
#[tokio::test]
async fn task_artifact_quota_is_atomic_and_bounded() {
    let f = Fixture::new().await;
    f.prepare().await;
    f.grant(Permission::Artifact, true).await;
    let task = f.submit("one").await;
    let mut conn = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(f.temp.path().join("state.sqlite")),
    )
    .await
    .unwrap();
    // Fill the persisted quota without making the test copy 100 MiB through the exporter.
    for _ in 0..10 {
        sqlx::query("INSERT INTO artifacts(id,task_id,owner,name,media_type,size,sha256,bytes) VALUES (?,?,?,'quota-fixture','application/octet-stream',10485760,'fixture',zeroblob(10485760))").bind(ArtifactId::new().to_string()).bind(task.task_id.to_string()).bind(f.owner.to_string()).execute(&mut conn).await.unwrap();
    }
    conn.close().await.unwrap();
    fs::write(f.temp.path().join("workspace/data"), b"x").unwrap();
    assert!(
        f.store
            .capture_artifact(f.owner, task.task_id, Path::new("data"), 3)
            .await
            .is_err()
    );
    assert_eq!(
        f.store
            .list_artifacts(f.owner, task.task_id, None, 100)
            .await
            .unwrap()
            .len(),
        10
    );
}

#[tokio::test]
async fn state_storage_rejects_public_directories_and_linked_databases() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let temp = private_temp();
    let public = temp.path().join("public");
    fs::create_dir(&public).unwrap();
    fs::set_permissions(&public, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(
        Store::open(&public.join("state.sqlite")).await,
        Err(StoreError::Denied)
    ));
    assert!(!public.join("state.sqlite").exists());
    let original = temp.path().join("original.sqlite");
    fs::write(&original, b"").unwrap();
    let link = temp.path().join("link.sqlite");
    symlink(&original, &link).unwrap();
    assert!(matches!(Store::open(&link).await, Err(StoreError::Denied)));
    let hardlink = temp.path().join("hard.sqlite");
    fs::hard_link(&original, &hardlink).unwrap();
    assert!(matches!(
        Store::open(&hardlink).await,
        Err(StoreError::Denied)
    ));
}

#[tokio::test]
async fn completed_capture_attaches_atomically_deduplicates_and_preserves_prior_bytes() {
    use bridge_store::tasks::Completion;
    let f = Fixture::new().await;
    f.prepare().await;
    f.grant(Permission::Artifact, true).await;
    let task = f.submit("capture-complete").await.task_id;
    let path = f.temp.path().join("workspace/result.txt");
    fs::write(&path, b"first snapshot").unwrap();
    assert!(
        f.store
            .capture_completed_artifact(f.owner, task, Path::new("result.txt"), 3)
            .await
            .is_err()
    );
    assert!(
        f.store
            .list_artifacts(f.owner, task, None, 100)
            .await
            .unwrap()
            .is_empty()
    );
    let dispatch = f
        .store
        .claim_next(4, TaskLimits::default())
        .await
        .unwrap()
        .unwrap();
    f.store
        .acknowledge_dispatch(f.owner, task, &dispatch.token, "turn", 5)
        .await
        .unwrap();
    f.store
        .complete(
            f.owner,
            task,
            &dispatch.token,
            "turn",
            Completion::Succeeded {
                summary: "done".into(),
                artifacts: vec![],
                changes: vec![],
                changes_complete: false,
            },
            6,
        )
        .await
        .unwrap();
    let first = f
        .store
        .capture_completed_artifact(f.owner, task, Path::new("result.txt"), 7)
        .await
        .unwrap();
    let retry = f
        .store
        .capture_completed_artifact(f.owner, task, Path::new("result.txt"), 8)
        .await
        .unwrap();
    assert_eq!(first.id, retry.id);
    fs::write(&path, b"second snapshot").unwrap();
    let second = f
        .store
        .capture_completed_artifact(f.owner, task, Path::new("result.txt"), 9)
        .await
        .unwrap();
    assert_ne!(first.id, second.id);
    let record = f.store.task(f.owner, task).await.unwrap().unwrap();
    match record.result.unwrap() {
        TaskResult::Complete {
            artifacts,
            summary,
            changes_complete,
            ..
        } => {
            assert_eq!(artifacts, vec![first.id, second.id]);
            assert_eq!(summary, "done");
            assert!(!changes_complete);
        }
        _ => panic!("missing result"),
    }
    let bytes = f
        .store
        .get_artifact(
            f.owner,
            &GetArtifact {
                artifact_id: first.id,
                offset: 0,
                length: 100,
            },
            10,
        )
        .await
        .unwrap();
    assert_eq!(STANDARD.decode(bytes.base64).unwrap(), b"first snapshot");
    assert!(
        f.store
            .capture_completed_artifact(PrincipalId::new(), task, Path::new("result.txt"), 11)
            .await
            .is_err()
    );
    assert!(
        f.store
            .capture_completed_artifact(f.owner, task, Path::new("../state.sqlite"), 11)
            .await
            .is_err()
    );
    f.grant(Permission::Artifact, false).await;
    assert!(
        f.store
            .capture_completed_artifact(f.owner, task, Path::new("result.txt"), 12)
            .await
            .is_err()
    );
    assert!(
        f.store
            .get_artifact(
                f.owner,
                &GetArtifact {
                    artifact_id: first.id,
                    offset: 0,
                    length: 100
                },
                12
            )
            .await
            .is_err()
    );
}
