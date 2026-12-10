use bridge_core::{Actor, Adapter};
use bridge_protocol::{requests::*, *};
use bridge_testkit::{DiscoveryAdapter, MessageOnlyService};
fn service() -> Service {
    Service {
        id: ServiceId::new(),
        owner: PrincipalId::new(),
        name: "fixture".into(),
        kind: ServiceKind::Agent,
        capabilities: Capabilities::default(),
    }
}
#[tokio::test]
async fn discovery_is_scoped_and_capabilities_do_not_grant_ownership() {
    let service = service();
    let workspace = WorkspaceId::new();
    let session = Session {
        id: SessionId::new(),
        service_id: service.id,
        workspace_id: workspace,
        active_task: None,
    };
    let adapter = DiscoveryAdapter::new(service.clone(), vec![session.clone()]);
    let request = ListSessions {
        agent_id: service.id,
        workspace_id: workspace,
        page: Pagination::default(),
    };
    assert!(
        adapter
            .service()
            .capabilities
            .require(Capability::DiscoverSessions)
            .is_ok()
    );
    assert_eq!(
        adapter
            .list_sessions(
                &Actor {
                    principal: PrincipalId::new()
                },
                request.clone()
            )
            .await
            .unwrap_err()
            .code,
        ErrorCode::PermissionDenied
    );
    let owner = Actor {
        principal: service.owner,
    };
    let page = adapter
        .list_sessions(&owner, request.clone())
        .await
        .unwrap();
    assert_eq!(page.items[0].id, session.id);
    let mut different = request;
    different.workspace_id = WorkspaceId::new();
    assert!(
        adapter
            .list_sessions(&owner, different)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    assert_eq!(
        adapter
            .cancel(
                &owner,
                CancelTask {
                    task_id: TaskId::new()
                }
            )
            .await
            .unwrap_err()
            .code,
        ErrorCode::UnsupportedOperation
    );
}
#[tokio::test]
async fn service_only_adapter_has_no_fabricated_agent_session() {
    let service = service();
    let actor = Actor {
        principal: service.owner,
    };
    let adapter = MessageOnlyService(service.clone());
    assert_eq!(adapter.service().kind, ServiceKind::Service);
    assert!(adapter.service().capabilities.operations.is_empty());
    assert_eq!(
        adapter
            .create_session(
                &actor,
                CreateSession {
                    agent_id: service.id,
                    workspace_id: WorkspaceId::new(),
                    idempotency_key: "test".into()
                }
            )
            .await
            .unwrap_err()
            .code,
        ErrorCode::UnsupportedOperation
    );
}
