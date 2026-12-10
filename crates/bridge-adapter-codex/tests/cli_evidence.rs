use bridge_adapter_codex::cli_events::MailboxEvidence;
#[test]
fn recorded_native_approval_block_is_partial_progress_not_a_successful_exchange() {
    // Reduced from the real 0.173.0 CLI trial. Identity, arguments, results,
    // model text and usage are omitted; native event names/status/error retained.
    let evidence = MailboxEvidence::from_jsonl(
        include_bytes!("fixtures/mailbox-approval-blocked.jsonl"),
        "osmosis",
    )
    .unwrap();
    assert_eq!(evidence.read_calls, 1);
    assert_eq!(evidence.send_calls, 0);
    assert_eq!(evidence.failed_calls, 1);
    assert_eq!(evidence.other_actions, 0);
    assert!(evidence.completed);
    assert!(evidence.approval_blocked);
    assert!(!evidence.validates_exchange());
}
