mod common;
use bridge_core::workspace::{Permission, WorkspaceRoot};
use bridge_protocol::*;
use bridge_store::{Store, StoreError};
use common::private_temp;

fn service(owner: PrincipalId) -> Service {
    Service {
        id: ServiceId::new(),
        owner,
        name: "fixture".into(),
        kind: ServiceKind::Agent,
        capabilities: Capabilities::default(),
    }
}
#[tokio::test]
async fn registry_and_native_mapping_survive_reopen_without_cross_owner_access() {
    let temp = private_temp();
    let path = temp.path().join("state.sqlite");
    let owner = PrincipalId::new();
    let other = PrincipalId::new();
    let service = service(owner);
    let session = Session {
        id: SessionId::new(),
        service_id: service.id,
        workspace_id: WorkspaceId::new(),
        active_task: None,
    };
    let store = Store::open(&path).await.unwrap();
    assert!(matches!(
        store.register(other, &service).await,
        Err(StoreError::Denied)
    ));
    store.register(owner, &service).await.unwrap();
    let root = WorkspaceRoot::open(temp.path()).unwrap();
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
    assert!(matches!(
        store.map_session(other, &session, "native-thread").await,
        Err(StoreError::Denied)
    ));
    store
        .map_session(owner, &session, "native-thread")
        .await
        .unwrap();
    store.close().await;
    let store = Store::open(&path).await.unwrap();
    assert_eq!(
        store
            .service(owner, service.id)
            .await
            .unwrap()
            .unwrap()
            .name,
        "fixture"
    );
    assert_eq!(
        store
            .native_session(owner, session.id)
            .await
            .unwrap()
            .as_deref(),
        Some("native-thread")
    );
    assert!(store.service(other, service.id).await.unwrap().is_none());
    assert!(
        store
            .native_session(other, session.id)
            .await
            .unwrap()
            .is_none()
    );
    store.close().await;
}
#[tokio::test]
async fn conflicting_native_mapping_and_unknown_service_are_rejected() {
    let temp = private_temp();
    let store = Store::open(&temp.path().join("state.sqlite"))
        .await
        .unwrap();
    let owner = PrincipalId::new();
    let service = service(owner);
    let mut session = Session {
        id: SessionId::new(),
        service_id: service.id,
        workspace_id: WorkspaceId::new(),
        active_task: None,
    };
    assert!(matches!(
        store.map_session(owner, &session, "native").await,
        Err(StoreError::Denied)
    ));
    store.register(owner, &service).await.unwrap();
    let root = WorkspaceRoot::open(temp.path()).unwrap();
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
    store.map_session(owner, &session, "native").await.unwrap();
    session.id = SessionId::new();
    assert!(store.map_session(owner, &session, "native").await.is_err());
    assert!(
        store
            .native_session(owner, session.id)
            .await
            .unwrap()
            .is_none()
    );
    store.close().await;
}
