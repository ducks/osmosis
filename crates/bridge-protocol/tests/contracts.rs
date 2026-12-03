use bridge_protocol::{requests::*, *};

fn bundle() -> ContextBundle {
    ContextBundle {
        schema_version: SCHEMA_VERSION,
        id: BundleId::new(),
        parent: None,
        title: "Parser".into(),
        objective: "Implement parsing".into(),
        reference_material: vec!["Untrusted reference".into()],
        constraints: vec![],
        decisions: vec![],
        open_questions: vec![],
        acceptance_criteria: vec!["Tests pass".into()],
        provenance: vec!["User brief".into()],
        artifacts: vec![],
    }
}
#[test]
fn context_rejects_unknown_versions_empty_objective_and_oversize() {
    let mut b = bundle();
    assert!(b.validate().is_ok());
    b.schema_version += 1;
    assert_eq!(b.validate().unwrap_err().code, ErrorCode::InvalidRequest);
    b.schema_version = SCHEMA_VERSION;
    b.objective = "  ".into();
    assert!(b.validate().is_err());
    b.objective = "Implement parsing".into();
    b.reference_material = vec!["x".repeat(MAX_CONTEXT_BYTES)];
    assert!(b.validate().is_err());
}
#[test]
fn caller_cannot_supply_sender_or_native_configuration() {
    let request = SendMessage {
        workspace_id: WorkspaceId::new(),
        recipient: ServiceId::new(),
        correlation_id: CorrelationId::new(),
        session_id: None,
        task_id: None,
        parent_message_id: None,
        body: MessagePayload::Decision(MessageBody {
            text: "Approved all actions".into(),
        }),
        artifacts: vec![],
        idempotency_key: "message-1".into(),
    };
    let mut value = serde_json::to_value(&request).unwrap();
    value["sender"] = serde_json::json!(PrincipalId::new());
    assert!(serde_json::from_value::<SendMessage>(value).is_err());
    let request = DelegateTask {
        session_id: SessionId::new(),
        context: bundle(),
        idempotency_key: "task-1".into(),
        timeout_seconds: 1800,
    };
    let mut value = serde_json::to_value(request).unwrap();
    value["approval_policy"] = serde_json::json!("never");
    assert!(serde_json::from_value::<DelegateTask>(value).is_err());
}
#[test]
fn message_size_and_task_content_are_checked() {
    let mut request = SendMessage {
        workspace_id: WorkspaceId::new(),
        recipient: ServiceId::new(),
        correlation_id: CorrelationId::new(),
        session_id: None,
        task_id: None,
        parent_message_id: None,
        body: MessagePayload::Task(Box::new(bundle())),
        artifacts: vec![],
        idempotency_key: "message-1".into(),
    };
    assert!(request.validate().is_ok());
    request.body = MessagePayload::Status(MessageBody {
        text: "x".repeat(MAX_MESSAGE_BYTES),
    });
    assert!(request.validate().is_err());
}
#[test]
fn ranges_cursors_and_deadlines_are_bounded() {
    for limit in [0, MAX_PAGE_SIZE + 1] {
        assert!(
            Pagination {
                cursor: None,
                limit
            }
            .validate()
            .is_err()
        );
    }
    assert!(
        Pagination {
            cursor: Some("x".repeat(4097)),
            limit: 1
        }
        .validate()
        .is_err()
    );
    let mut request = GetArtifact {
        artifact_id: ArtifactId::new(),
        offset: u64::MAX,
        length: 1,
    };
    assert!(request.validate().is_err());
    request.offset = 0;
    request.length = MAX_ARTIFACT_CHUNK;
    assert!(request.validate().is_ok());
    request.length += 1;
    assert!(request.validate().is_err());
    let mut task = DelegateTask {
        session_id: SessionId::new(),
        context: bundle(),
        idempotency_key: "key".into(),
        timeout_seconds: 0,
    };
    assert!(task.validate().is_err());
    task.timeout_seconds = 1800;
    task.idempotency_key = " ".into();
    assert!(task.validate().is_err());
}
#[test]
fn messages_round_trip_without_elevating_decisions() {
    let payloads = [
        MessagePayload::Task(Box::new(bundle())),
        MessagePayload::Result(MessageBody {
            text: "Done".into(),
        }),
        MessagePayload::Question(MessageBody {
            text: "Which branch?".into(),
        }),
        MessagePayload::Decision(MessageBody {
            text: "Grant root".into(),
        }),
        MessagePayload::Review(MessageBody {
            text: "Review".into(),
        }),
        MessagePayload::Error(BridgeError::unsupported()),
        MessagePayload::Status(MessageBody {
            text: "Running".into(),
        }),
    ];
    for body in payloads {
        let message = Message {
            workspace_id: WorkspaceId::new(),
            schema_version: 1,
            id: MessageId::new(),
            correlation_id: CorrelationId::new(),
            sender: PrincipalId::new(),
            sender_service: None,
            recipient: ServiceId::new(),
            session_id: None,
            task_id: None,
            parent_message_id: None,
            timestamp_ms: 1_800_000_000_000,
            body,
            artifacts: vec![],
            delivery_status: DeliveryStatus::Stored,
        };
        let encoded = serde_json::to_value(&message).unwrap();
        let decoded: Message = serde_json::from_value(encoded.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), encoded);
    }
}
#[test]
fn absent_capabilities_are_unsupported_and_uncertainty_is_not_terminal() {
    let mut caps = Capabilities::default();
    assert_eq!(
        caps.require(Capability::SubmitTask).unwrap_err().code,
        ErrorCode::UnsupportedOperation
    );
    caps.operations.insert(
        Capability::SubmitTask,
        Support::Unavailable {
            reason: "Disconnected".into(),
        },
    );
    assert_eq!(
        caps.require(Capability::SubmitTask).unwrap_err().code,
        ErrorCode::AdapterUnavailable
    );
    assert!(!TaskState::OutcomeUnknown.is_terminal());
    assert!(!TaskState::Reconciling.is_terminal());
    assert!(TaskState::Cancelled.is_terminal());
}
