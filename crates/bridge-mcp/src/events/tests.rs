use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use bridge_core::workspace::{Permission, WorkspaceRoot};
use bridge_protocol::*;
use bridge_store::credentials::CredentialScope;
use std::{
    future::Future,
    pin::Pin,
    sync::{
        Mutex,
        atomic::{AtomicU16, Ordering},
    },
};

#[derive(Default)]
struct Receiver {
    events: Mutex<Vec<Value>>,
    signatures: Mutex<Vec<String>>,
    status: AtomicU16,
    wrong_challenge: std::sync::atomic::AtomicBool,
}
impl Transport for Receiver {
    fn post<'a>(
        &'a self,
        _url: &'a str,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    ) -> Pin<Box<dyn Future<Output = Result<transport::Reply, Failure>> + Send + 'a>> {
        Box::pin(async move {
            let value: Value = serde_json::from_slice(&body).unwrap();
            if value["type"] == "verification" {
                return Ok(transport::Reply{status:200,body:serde_json::to_vec(&json!({"challenge":if self.wrong_challenge.load(Ordering::SeqCst){json!("wrong")}else{value["challenge"].clone()}})).unwrap()});
            }
            self.events.lock().unwrap().push(value);
            self.signatures.lock().unwrap().push(
                headers
                    .iter()
                    .find(|(k, _)| k == "webhook-signature")
                    .unwrap()
                    .1
                    .clone(),
            );
            Ok(transport::Reply {
                status: self.status.load(Ordering::SeqCst),
                body: vec![],
            })
        })
    }
}
struct Fixture {
    dir: tempfile::TempDir,
    events: Arc<Events>,
    receiver: Arc<Receiver>,
    owner: PrincipalId,
    workspace: WorkspaceId,
    service: ServiceId,
    credential: CredentialId,
}
impl Fixture {
    async fn new() -> Self {
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(std::fs::Permissions::from_mode(0o700));
        }
        let dir = builder.tempdir().unwrap();
        let store = Arc::new(Store::open(&dir.path().join("state.sqlite")).await.unwrap());
        let owner = PrincipalId::new();
        let workspace = WorkspaceId::new();
        let service = ServiceId::new();
        store
            .configure_workspace(
                owner,
                workspace,
                &WorkspaceRoot::open(dir.path()).unwrap(),
                0,
            )
            .await
            .unwrap();
        store
            .register(
                owner,
                &Service {
                    id: service,
                    owner,
                    name: "inbox".into(),
                    kind: ServiceKind::Service,
                    capabilities: Capabilities::default(),
                },
            )
            .await
            .unwrap();
        for permission in [Permission::Read, Permission::Message] {
            store
                .set_workspace_grant(owner, workspace, service, permission, true, 0)
                .await
                .unwrap();
        }
        let now = crate::mailbox::now_ms().unwrap();
        let credential = store
            .issue_mailbox_credential(
                &CredentialScope {
                    owner,
                    workspace_id: workspace,
                    service_id: service,
                    send_to: None,
                    can_read: true,
                    expires_ms: now + 600_000,
                },
                now,
            )
            .await
            .unwrap();
        let receiver = Arc::new(Receiver::default());
        receiver.status.store(200, Ordering::SeqCst);
        let mut events = Events::new(
            store,
            credential.secret().into(),
            "test subject",
            EventConfig {
                allowed_callback_hosts: vec!["callback.example".into()],
            },
        )
        .unwrap();
        Arc::get_mut(&mut events).unwrap().transport = receiver.clone();
        Self {
            dir,
            events,
            receiver,
            owner,
            workspace,
            service,
            credential: credential.id,
        }
    }
    fn subscription(&self) -> Value {
        json!({"name":"message.created","arguments":{"workspace_id":self.workspace,"recipient":self.service},"delivery":{"mode":"webhook","url":"https://callback.example/events","secret":format!("whsec_{}",STANDARD.encode([7;32]))},"cursor":null})
    }
    async fn send(&self, key: &str) -> Message {
        self.events
            .store
            .send_message(
                self.owner,
                &requests::SendMessage {
                    workspace_id: self.workspace,
                    recipient: self.service,
                    correlation_id: CorrelationId::new(),
                    session_id: None,
                    task_id: None,
                    parent_message_id: None,
                    body: MessagePayload::Question(MessageBody {
                        text: "Private content must not be pushed in notifications".into(),
                    }),
                    artifacts: vec![],
                    idempotency_key: key.into(),
                },
                crate::mailbox::now_ms().unwrap(),
            )
            .await
            .unwrap()
    }
}
#[tokio::test]
async fn lifecycle_filters_rotation_restart_and_unsubscribe() {
    let mut f = Fixture::new().await;
    f.send("old").await;
    let p = f.subscription();
    let first = f
        .events
        .handle("events/subscribe", Some(p.clone()))
        .await
        .unwrap();
    let retry = f
        .events
        .handle("events/subscribe", Some(p.clone()))
        .await
        .unwrap();
    assert_eq!(first["id"], retry["id"]);
    f.events.tick().await.unwrap();
    assert!(f.receiver.events.lock().unwrap().is_empty());
    let message = f.send("new").await;
    let mut rotated = p.clone();
    rotated["delivery"]["secret"] = json!(format!("whsec_{}", STANDARD.encode([8; 32])));
    f.events
        .handle("events/subscribe", Some(rotated))
        .await
        .unwrap();
    // Reconstruct runtime and reopen SQLite; no in-memory queue carries the event.
    let mut restarted = Events::new(
        Arc::new(
            Store::open(&f.dir.path().join("state.sqlite"))
                .await
                .unwrap(),
        ),
        f.events.token.clone(),
        "test subject",
        f.events.validator.config.clone(),
    )
    .unwrap();
    Arc::get_mut(&mut restarted).unwrap().transport = f.receiver.clone();
    f.events = restarted;
    f.events.tick().await.unwrap();
    let delivered = f.receiver.events.lock().unwrap()[0].clone();
    assert_eq!(delivered["data"]["message_id"], message.id.to_string());
    assert!(!delivered.to_string().contains("Private content"));
    assert_eq!(
        f.receiver.signatures.lock().unwrap()[0].split(' ').count(),
        2
    );
    f.events.tick().await.unwrap();
    assert_eq!(f.receiver.events.lock().unwrap().len(), 1);
    f.events
        .handle("events/unsubscribe", Some(p.clone()))
        .await
        .unwrap();
    f.events
        .handle("events/unsubscribe", Some(p))
        .await
        .unwrap();
    f.send("after unsubscribe").await;
    f.events.tick().await.unwrap();
    assert_eq!(f.receiver.events.lock().unwrap().len(), 1);
}
#[tokio::test]
async fn validation_and_revocation_fail_closed() {
    let f = Fixture::new().await;
    let p = f.subscription();
    for (pointer, value) in [
        ("/arguments/recipient", json!(ServiceId::new())),
        ("/delivery/mode", json!("stream")),
        ("/delivery/url", json!("https://evil.example/events")),
        ("/delivery/secret", json!("invalid")),
        ("/cursor", json!("replay")),
    ] {
        let mut invalid = p.clone();
        *invalid.pointer_mut(pointer).unwrap() = value;
        assert!(
            f.events
                .handle("events/subscribe", Some(invalid))
                .await
                .is_err()
        );
    }
    f.receiver.wrong_challenge.store(true, Ordering::SeqCst);
    assert_eq!(
        f.events
            .handle("events/subscribe", Some(p.clone()))
            .await
            .unwrap_err()
            .code,
        ErrorCode(-32015)
    );
    f.receiver.wrong_challenge.store(false, Ordering::SeqCst);
    f.events.handle("events/subscribe", Some(p)).await.unwrap();
    f.send("new").await;
    f.events
        .store
        .revoke_mailbox_credential(f.owner, f.credential, crate::mailbox::now_ms().unwrap())
        .await
        .unwrap();
    assert!(f.events.tick().await.is_err());
    assert!(f.receiver.events.lock().unwrap().is_empty());
    assert!(f.events.handle("events/list", None).await.is_err());
}
#[tokio::test]
async fn claims_retry_with_same_identity_and_stop_permanent_failures() {
    let f = Fixture::new().await;
    f.events
        .handle("events/subscribe", Some(f.subscription()))
        .await
        .unwrap();
    f.send("new").await;
    let now = crate::mailbox::now_ms().unwrap();
    let first = f
        .events
        .store
        .claim_event(&f.events.token, &f.events.binding, now)
        .await
        .unwrap()
        .unwrap();
    assert!(
        f.events
            .store
            .claim_event(&f.events.token, &f.events.binding, now + 1)
            .await
            .unwrap()
            .is_none()
    );
    f.events
        .store
        .finish_event(&first, false, false, now)
        .await
        .unwrap();
    let second = f
        .events
        .store
        .claim_event(&f.events.token, &f.events.binding, now + 2001)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first.message_id, second.message_id);
    assert_eq!(second.attempt, 2);
    // Stale lease completion cannot acknowledge the newer claim.
    f.events
        .store
        .finish_event(&first, true, false, now + 2002)
        .await
        .unwrap();
    f.events
        .store
        .finish_event(&second, false, true, now + 2003)
        .await
        .unwrap();
    assert!(
        f.events
            .store
            .claim_event(&f.events.token, &f.events.binding, now + 60_000)
            .await
            .unwrap()
            .is_none()
    );
}
#[tokio::test]
async fn expiry_and_unsubscribe_fence_inflight_acknowledgements() {
    let f = Fixture::new().await;
    let mut p = f.subscription();
    p["ttlMs"] = json!(1);
    f.events.handle("events/subscribe", Some(p)).await.unwrap();
    f.send("new").await;
    let now = crate::mailbox::now_ms().unwrap();
    assert!(
        f.events
            .store
            .claim_event(&f.events.token, &f.events.binding, now + 2)
            .await
            .unwrap()
            .is_none()
    );
    f.events
        .handle("events/subscribe", Some(f.subscription()))
        .await
        .unwrap();
    f.send("newer").await;
    let claim = f
        .events
        .store
        .claim_event(&f.events.token, &f.events.binding, now + 10)
        .await
        .unwrap()
        .unwrap();
    f.events
        .handle("events/unsubscribe", Some(f.subscription()))
        .await
        .unwrap();
    f.events
        .store
        .finish_event(&claim, true, false, now + 11)
        .await
        .unwrap();
    assert!(
        f.events
            .store
            .claim_event(&f.events.token, &f.events.binding, now + 12)
            .await
            .unwrap()
            .is_none()
    );
}
#[test]
fn callback_policy_and_signing_vector() {
    for ip in [
        "127.0.0.1",
        "10.1.2.3",
        "169.254.169.254",
        "100.64.0.1",
        "192.0.2.1",
        "224.0.0.1",
        "::1",
        "::ffff:127.0.0.1",
        "fe80::1",
        "fc00::1",
        "2001:db8::1",
        "2002:7f00:1::",
    ] {
        assert!(!transport::public_ip(ip.parse().unwrap()), "{ip}");
    }
    assert!(transport::public_ip("8.8.8.8".parse().unwrap()));
    assert!(transport::public_ip(
        "2606:4700:4700::1111".parse().unwrap()
    ));
    let transport = PublicHttps {
        config: EventConfig {
            allowed_callback_hosts: vec!["callback.example".into()],
        },
    };
    for url in [
        "http://callback.example",
        "https://user:pass@callback.example",
        "https://callback.example:8443",
        "https://callback.example/#x",
        "https://other.example",
    ] {
        assert!(transport.url(url).is_err());
    }
    assert!(
        transport
            .url("https://callback.example/path?opaque=token")
            .is_ok()
    );
    // Expected value generated independently with Python hmac + hashlib.
    let secret = format!("whsec_{}", STANDARD.encode([7; 32]));
    assert_eq!(
        transport::signature(&secret, "msg_test", 1700000000, b"{}").unwrap(),
        "v1,HuOvTfQvT4drgxhVi0QXEBwsL7rrXD13voQPdFXTfZA="
    );
}

#[tokio::test]
async fn production_transport_blocks_loopback_and_retry_budget_is_bounded() {
    let transport = PublicHttps {
        config: EventConfig {
            allowed_callback_hosts: vec!["127.0.0.1".into()],
        },
    };
    assert!(
        transport
            .post("https://127.0.0.1/callback", vec![], vec![])
            .await
            .is_err()
    );
    let f = Fixture::new().await;
    f.events
        .handle("events/subscribe", Some(f.subscription()))
        .await
        .unwrap();
    f.send("new").await;
    let now = crate::mailbox::now_ms().unwrap();
    for attempt in 0..5 {
        let claimed = f
            .events
            .store
            .claim_event(&f.events.token, &f.events.binding, now + attempt * 60_000)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(claimed.attempt, attempt + 1);
        f.events
            .store
            .finish_event(&claimed, false, false, now + attempt * 60_000)
            .await
            .unwrap();
    }
    assert!(
        f.events
            .store
            .claim_event(&f.events.token, &f.events.binding, now + 300_000)
            .await
            .unwrap()
            .is_none()
    );
}

#[test]
fn event_setup_rejects_each_missing_storage_operation() {
    struct Backend(std::collections::BTreeSet<StorageOperation>);
    #[async_trait::async_trait]
    impl bridge_store::StorageBackend for Backend {
        fn name(&self) -> &'static str {
            "event-capability-fixture"
        }
        fn capabilities(&self) -> std::collections::BTreeSet<StorageOperation> {
            self.0.clone()
        }
    }
    let required = std::collections::BTreeSet::from([
        StorageOperation::MailboxCredentialScope,
        StorageOperation::ReadMessagesWithCredential,
        StorageOperation::SaveSubscription,
        StorageOperation::RemoveSubscription,
        StorageOperation::ClaimEvent,
        StorageOperation::FinishEvent,
    ]);
    for missing in &required {
        let mut operations = required.clone();
        operations.remove(missing);
        let result = Events::new(
            Arc::new(Store::from_backend(Backend(operations))),
            "fixture-token".into(),
            "fixture-identity",
            EventConfig {
                allowed_callback_hosts: vec!["callback.example".into()],
            },
        );
        assert!(matches!(
            result,
            Err("Storage backend does not support the complete mailbox events lifecycle")
        ));
    }
}
