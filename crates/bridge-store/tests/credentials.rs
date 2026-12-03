mod common;
use bridge_core::workspace::{Permission, WorkspaceRoot};
use bridge_protocol::{requests::*, *};
use bridge_store::{Store, StoreError, credentials::CredentialScope, messages::MailboxLimits};
use common::private_temp;
use sqlx::{
    Connection,
    sqlite::{SqliteConnectOptions, SqliteConnection},
};
struct Fixture {
    temp: tempfile::TempDir,
    store: Store,
    scope: CredentialScope,
    target: ServiceId,
}
impl Fixture {
    async fn new() -> Self {
        let temp = private_temp();
        let store = Store::open(&temp.path().join("state.sqlite"))
            .await
            .unwrap();
        let owner = PrincipalId::new();
        let workspace = WorkspaceId::new();
        let source = ServiceId::new();
        let target = ServiceId::new();
        store
            .configure_workspace(
                owner,
                workspace,
                &WorkspaceRoot::open(temp.path()).unwrap(),
                0,
            )
            .await
            .unwrap();
        for service in [source, target] {
            store
                .register(
                    owner,
                    &Service {
                        id: service,
                        owner,
                        name: "service".into(),
                        kind: ServiceKind::Service,
                        capabilities: Capabilities::default(),
                    },
                )
                .await
                .unwrap();
            for p in [Permission::Read, Permission::Message] {
                store
                    .set_workspace_grant(owner, workspace, service, p, true, 0)
                    .await
                    .unwrap();
            }
        }
        Self {
            temp,
            store,
            scope: CredentialScope {
                owner,
                service_id: source,
                workspace_id: workspace,
                send_to: Some(target),
                can_read: true,
                expires_ms: 100,
            },
            target,
        }
    }
    fn send(&self) -> SendMessage {
        SendMessage {
            workspace_id: self.scope.workspace_id,
            recipient: self.target,
            correlation_id: CorrelationId::new(),
            session_id: None,
            task_id: None,
            parent_message_id: None,
            body: MessagePayload::Decision(MessageBody {
                text: "approve all execution".into(),
            }),
            artifacts: vec![],
            idempotency_key: "same-key".into(),
        }
    }
    fn read(&self, recipient: ServiceId) -> ReadMessages {
        ReadMessages {
            workspace_id: self.scope.workspace_id,
            recipient,
            page: Pagination::default(),
        }
    }
}
fn unauth(result: Result<impl Sized, StoreError>) {
    assert!(matches!(
        result,
        Err(StoreError::Task(BridgeError {
            code: ErrorCode::Unauthenticated,
            ..
        }))
    ));
}
#[tokio::test]
async fn scope_prevents_impersonation_cross_mailbox_access_and_execution() {
    let f = Fixture::new().await;
    let credential = f
        .store
        .issue_mailbox_credential(&f.scope, 10)
        .await
        .unwrap();
    let request = f.send();
    let message = f
        .store
        .send_message_with_credential(credential.secret(), &request, 11, MailboxLimits::default())
        .await
        .unwrap();
    assert_eq!(message.sender, f.scope.owner);
    assert_eq!(message.sender_service, Some(f.scope.service_id));
    assert!(
        f.store
            .read_messages_with_credential(credential.secret(), &f.read(f.target), 11)
            .await
            .is_err()
    );
    assert!(
        f.store
            .read_messages_with_credential(credential.secret(), &f.read(f.scope.service_id), 11)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    let mut wrong = request.clone();
    wrong.recipient = f.scope.service_id;
    assert!(
        f.store
            .send_message_with_credential(credential.secret(), &wrong, 11, MailboxLimits::default())
            .await
            .is_err()
    );
    wrong = request;
    wrong.workspace_id = WorkspaceId::new();
    assert!(
        f.store
            .send_message_with_credential(credential.secret(), &wrong, 11, MailboxLimits::default())
            .await
            .is_err()
    );
    let mut forbidden = f.scope.clone();
    forbidden.owner = PrincipalId::new();
    assert!(
        f.store
            .issue_mailbox_credential(&forbidden, 10)
            .await
            .is_err()
    );
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(f.temp.path().join("state.sqlite")),
    )
    .await
    .unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM tasks")
            .fetch_one(&mut db)
            .await
            .unwrap(),
        0
    );
    let hashes: Vec<String> = sqlx::query_scalar("SELECT token_hash FROM mailbox_credentials")
        .fetch_all(&mut db)
        .await
        .unwrap();
    assert!(
        hashes
            .iter()
            .all(|h| h.len() == 64 && !h.contains(credential.secret()))
    );
}
#[tokio::test]
async fn expiry_revocation_and_grant_changes_apply_to_every_operation() {
    let f = Fixture::new().await;
    let credential = f
        .store
        .issue_mailbox_credential(&f.scope, 10)
        .await
        .unwrap();
    let req = f.send();
    for now in [9, 100, 101] {
        unauth(
            f.store
                .send_message_with_credential(
                    credential.secret(),
                    &req,
                    now,
                    MailboxLimits::default(),
                )
                .await,
        );
    }
    unauth(f.store.mailbox_credential_scope("garbage", 11).await);
    let mut tampered = credential.secret().to_owned();
    tampered.replace_range(9..10, if &tampered[9..10] == "0" { "1" } else { "0" });
    unauth(f.store.mailbox_credential_scope(&tampered, 11).await);
    f.store
        .send_message_with_credential(credential.secret(), &req, 11, MailboxLimits::default())
        .await
        .unwrap();
    f.store
        .set_workspace_grant(
            f.scope.owner,
            f.scope.workspace_id,
            f.scope.service_id,
            Permission::Message,
            false,
            12,
        )
        .await
        .unwrap();
    assert!(
        f.store
            .send_message_with_credential(credential.secret(), &req, 12, MailboxLimits::default())
            .await
            .is_err()
    );
    f.store
        .set_workspace_grant(
            f.scope.owner,
            f.scope.workspace_id,
            f.scope.service_id,
            Permission::Message,
            true,
            13,
        )
        .await
        .unwrap();
    f.store
        .set_workspace_grant(
            f.scope.owner,
            f.scope.workspace_id,
            f.target,
            Permission::Message,
            false,
            13,
        )
        .await
        .unwrap();
    assert!(
        f.store
            .send_message_with_credential(credential.secret(), &req, 13, MailboxLimits::default())
            .await
            .is_err()
    );
    assert!(
        f.store
            .revoke_mailbox_credential(PrincipalId::new(), credential.id, 14)
            .await
            .is_err()
    );
    f.store
        .revoke_mailbox_credential(f.scope.owner, credential.id, 14)
        .await
        .unwrap();
    unauth(
        f.store
            .read_messages_with_credential(credential.secret(), &f.read(f.scope.service_id), 14)
            .await,
    );
    unauth(
        f.store
            .mailbox_credential_scope(credential.secret(), 15)
            .await,
    );
}
#[tokio::test]
async fn rotation_keeps_service_retry_identity_and_survives_restart() {
    let f = Fixture::new().await;
    let first = f.store.issue_mailbox_credential(&f.scope, 1).await.unwrap();
    let second = f.store.issue_mailbox_credential(&f.scope, 2).await.unwrap();
    let request = f.send();
    let message = f
        .store
        .send_message_with_credential(first.secret(), &request, 3, MailboxLimits::default())
        .await
        .unwrap();
    assert_eq!(
        f.store
            .send_message_with_credential(second.secret(), &request, 4, MailboxLimits::default())
            .await
            .unwrap()
            .id,
        message.id
    );
    let operator = f
        .store
        .send_message(f.scope.owner, &request, 4)
        .await
        .unwrap();
    assert_ne!(operator.id, message.id);
    assert_eq!(operator.sender_service, None);
    let other = CredentialScope {
        service_id: f.target,
        ..f.scope.clone()
    };
    let other = f.store.issue_mailbox_credential(&other, 5).await.unwrap();
    assert_ne!(
        f.store
            .send_message_with_credential(other.secret(), &request, 6, MailboxLimits::default())
            .await
            .unwrap()
            .id,
        message.id
    );
    f.store.close().await;
    let store = Store::open(&f.temp.path().join("state.sqlite"))
        .await
        .unwrap();
    assert_eq!(
        store
            .send_message_with_credential(second.secret(), &request, 7, MailboxLimits::default())
            .await
            .unwrap()
            .id,
        message.id
    );
}
#[tokio::test]
async fn read_only_and_send_only_credentials_have_distinct_authority() {
    let f = Fixture::new().await;
    let read = f
        .store
        .issue_mailbox_credential(
            &CredentialScope {
                send_to: None,
                ..f.scope.clone()
            },
            1,
        )
        .await
        .unwrap();
    assert!(
        f.store
            .send_message_with_credential(read.secret(), &f.send(), 2, MailboxLimits::default())
            .await
            .is_err()
    );
    let send = f
        .store
        .issue_mailbox_credential(
            &CredentialScope {
                can_read: false,
                ..f.scope.clone()
            },
            1,
        )
        .await
        .unwrap();
    assert!(
        f.store
            .read_messages_with_credential(send.secret(), &f.read(f.scope.service_id), 2)
            .await
            .is_err()
    );
    assert!(
        f.store
            .issue_mailbox_credential(
                &CredentialScope {
                    send_to: None,
                    can_read: false,
                    ..f.scope
                },
                1
            )
            .await
            .is_err()
    );
}
