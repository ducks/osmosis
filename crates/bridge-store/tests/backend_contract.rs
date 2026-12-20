use bridge_protocol::{requests::ReadMessages, *};
use bridge_store::{StorageBackend, StorageConfig, StorageOperation, Store, StoreError};
use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

struct ReadOnlyBackend {
    owner: PrincipalId,
    reads: Arc<AtomicBool>,
    closed: Arc<AtomicBool>,
    advertise: bool,
}
#[async_trait::async_trait]
impl StorageBackend for ReadOnlyBackend {
    fn name(&self) -> &'static str {
        "test_read_only"
    }
    fn capabilities(&self) -> BTreeSet<StorageOperation> {
        if self.advertise {
            BTreeSet::from([StorageOperation::ReadMessages])
        } else {
            BTreeSet::new()
        }
    }
    async fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }
    async fn read_messages(
        &self,
        owner: PrincipalId,
        _: &ReadMessages,
    ) -> Result<Page<Message>, StoreError> {
        self.reads.store(true, Ordering::SeqCst);
        if owner != self.owner {
            return Err(StoreError::Denied);
        }
        Ok(Page {
            items: vec![],
            next_cursor: None,
            coverage: "test_fixture".into(),
        })
    }
}
fn unsupported<T>(result: Result<T, StoreError>) {
    assert!(matches!(
        result,
        Err(StoreError::Task(BridgeError {
            code: ErrorCode::UnsupportedOperation,
            ..
        }))
    ));
}

#[tokio::test]
async fn independent_backend_dispatches_checks_capabilities_and_preserves_denial() {
    let owner = PrincipalId::new();
    let reads = Arc::new(AtomicBool::new(false));
    let closed = Arc::new(AtomicBool::new(false));
    let request = ReadMessages {
        workspace_id: WorkspaceId::new(),
        recipient: ServiceId::new(),
        page: Default::default(),
    };
    let store = Store::from_backend(ReadOnlyBackend {
        owner,
        reads: reads.clone(),
        closed: closed.clone(),
        advertise: true,
    });
    assert_eq!(store.backend_name(), "test_read_only");
    assert!(
        store
            .read_messages(owner, &request)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    assert!(reads.load(Ordering::SeqCst));
    assert!(matches!(
        store.read_messages(PrincipalId::new(), &request).await,
        Err(StoreError::Denied)
    ));
    unsupported(store.project_updates(owner, "project", 0, 10).await);
    unsupported(
        store
            .publish_project_update(
                owner,
                WorkspaceId::new(),
                ServiceId::new(),
                0,
                bridge_store::messages::MailboxLimits::default(),
            )
            .await,
    );
    unsupported(store.recover_inflight(0).await);
    unsupported(store.lock_runtime());
    store.close().await;
    assert!(closed.load(Ordering::SeqCst));

    reads.store(false, Ordering::SeqCst);
    let store = Store::from_backend(ReadOnlyBackend {
        owner,
        reads: reads.clone(),
        closed,
        advertise: false,
    });
    unsupported(store.read_messages(owner, &request).await);
    assert!(
        !reads.load(Ordering::SeqCst),
        "Unadvertised operations must not reach the backend"
    );
}

struct MissingImplementation;
#[async_trait::async_trait]
impl StorageBackend for MissingImplementation {
    fn name(&self) -> &'static str {
        "incomplete"
    }
    fn capabilities(&self) -> BTreeSet<StorageOperation> {
        BTreeSet::from([StorageOperation::RecoverInflight])
    }
}
#[tokio::test]
async fn advertising_an_unimplemented_operation_does_not_simulate_success() {
    unsupported(
        Store::from_backend(MissingImplementation)
            .recover_inflight(0)
            .await,
    );
}

#[tokio::test]
async fn sqlite_config_uses_real_backend_and_unknown_backends_never_fall_back() {
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let dir = builder.tempdir().unwrap();
    let config: StorageConfig = serde_json::from_value(
        serde_json::json!({"backend":"sqlite","path":dir.path().join("state.sqlite")}),
    )
    .unwrap();
    let store = Store::open_config(&config).await.unwrap();
    assert_eq!(store.backend_name(), "sqlite");
    assert!(
        store
            .capabilities()
            .contains(&StorageOperation::SendMessageWithCredential)
    );
    store.close().await;
    for backend in ["postgres", "discourse", "typo"] {
        unsupported(Store::backend_capabilities(backend));
        assert!(
            serde_json::from_value::<StorageConfig>(
                serde_json::json!({"backend":backend,"path":"ignored"})
            )
            .is_err()
        );
    }
}
