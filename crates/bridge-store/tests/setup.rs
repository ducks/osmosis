mod common;
use bridge_core::workspace::{Permission, WorkspaceRoot};
use bridge_protocol::*;
use bridge_store::{
    Store,
    setup::{MailboxService, MailboxSetup},
};
use common::private_temp;
use sqlx::{
    Connection,
    sqlite::{SqliteConnectOptions, SqliteConnection},
};
#[tokio::test]
async fn setup_is_atomic_and_never_overwrites_resources_or_restores_grants() {
    let temp = private_temp();
    let path = temp.path().join("state.sqlite");
    let store = Store::open(&path).await.unwrap();
    let root = WorkspaceRoot::open(temp.path()).unwrap();
    let owner = PrincipalId::new();
    let workspace = WorkspaceId::new();
    let existing = ServiceId::new();
    let added = ServiceId::new();
    store
        .register(
            owner,
            &Service {
                id: existing,
                owner,
                name: "Existing".into(),
                kind: ServiceKind::Service,
                capabilities: Capabilities::default(),
            },
        )
        .await
        .unwrap();
    let mut setup = MailboxSetup {
        owner,
        workspace_id: workspace,
        services: vec![
            MailboxService {
                id: added,
                name: "New".into(),
            },
            MailboxService {
                id: existing,
                name: "Replacement".into(),
            },
        ],
    };
    assert!(store.initialize_mailboxes(&setup, &root, 0).await.is_err());
    assert!(store.service(owner, added).await.unwrap().is_none());
    assert_eq!(
        store.service(owner, existing).await.unwrap().unwrap().name,
        "Existing"
    );
    let mut db = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM workspaces")
            .fetch_one(&mut db)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM permission_audit")
            .fetch_one(&mut db)
            .await
            .unwrap(),
        0
    );
    setup.services.pop();
    store.initialize_mailboxes(&setup, &root, 1).await.unwrap();
    for permission in [Permission::Read, Permission::Message] {
        store
            .check_workspace_grant(owner, added, workspace, permission)
            .await
            .unwrap();
    }
    for permission in [Permission::Execute, Permission::Artifact] {
        assert!(
            store
                .check_workspace_grant(owner, added, workspace, permission)
                .await
                .is_err()
        );
    }
    store
        .set_workspace_grant(owner, workspace, added, Permission::Read, false, 2)
        .await
        .unwrap();
    assert!(store.initialize_mailboxes(&setup, &root, 3).await.is_err());
    assert!(
        store
            .check_workspace_grant(owner, added, workspace, Permission::Read)
            .await
            .is_err()
    );
}
#[test]
fn setup_rejects_ambiguous_or_unbounded_service_definitions() {
    let mut setup = MailboxSetup {
        owner: PrincipalId::new(),
        workspace_id: WorkspaceId::new(),
        services: vec![],
    };
    assert!(setup.validate().is_err());
    let service = MailboxService {
        id: ServiceId::new(),
        name: "one".into(),
    };
    setup.services = vec![service.clone(), service.clone()];
    assert!(setup.validate().is_err());
    setup.services = vec![service];
    setup.services[0].name = "\nspoof".into();
    assert!(setup.validate().is_err());
}

#[tokio::test]
async fn local_agent_attachment_requires_owned_matching_root_and_fresh_service() {
    let temp = private_temp();
    let other = private_temp();
    let store = Store::open(&temp.path().join("state.sqlite"))
        .await
        .unwrap();
    let root = WorkspaceRoot::open(temp.path()).unwrap();
    let owner = PrincipalId::new();
    let workspace = WorkspaceId::new();
    store
        .configure_workspace(owner, workspace, &root, 0)
        .await
        .unwrap();
    let mut setup = MailboxSetup {
        owner,
        workspace_id: workspace,
        services: vec![MailboxService {
            id: ServiceId::new(),
            name: "Local agent".into(),
        }],
    };
    assert!(
        store
            .initialize_local_agent_in_workspace(
                &setup,
                &WorkspaceRoot::open(other.path()).unwrap(),
                1
            )
            .await
            .is_err()
    );
    setup.owner = PrincipalId::new();
    assert!(
        store
            .initialize_local_agent_in_workspace(&setup, &root, 1)
            .await
            .is_err()
    );
    setup.owner = owner;
    assert!(
        store
            .service(owner, setup.services[0].id)
            .await
            .unwrap()
            .is_none()
    );
    store
        .initialize_local_agent_in_workspace(&setup, &root, 1)
        .await
        .unwrap();
    let id = setup.services[0].id;
    assert_eq!(
        store.service(owner, id).await.unwrap().unwrap().kind,
        ServiceKind::Agent
    );
    for p in [Permission::Read, Permission::Execute] {
        store
            .check_workspace_grant(owner, id, workspace, p)
            .await
            .unwrap();
    }
    for p in [Permission::Message, Permission::Artifact] {
        assert!(
            store
                .check_workspace_grant(owner, id, workspace, p)
                .await
                .is_err()
        );
    }
    store
        .set_workspace_grant(owner, workspace, id, Permission::Execute, false, 2)
        .await
        .unwrap();
    assert!(
        store
            .initialize_local_agent_in_workspace(&setup, &root, 3)
            .await
            .is_err()
    );
    assert!(
        store
            .check_workspace_grant(owner, id, workspace, Permission::Execute)
            .await
            .is_err()
    );
}
