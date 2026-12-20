use bridge_mcp::planned_tools;
#[test]
fn catalog_is_complete_with_explicit_mutation_hints_and_schemas() {
    let tools = planned_tools();
    let expected = [
        "list_agents",
        "get_agent_capabilities",
        "list_sessions",
        "get_session",
        "create_session",
        "delegate_task",
        "resume_session",
        "get_task_status",
        "get_task_result",
        "cancel_task",
        "send_message",
        "read_messages",
        "list_artifacts",
        "get_connection_info",
        "get_artifact",
    ];
    assert_eq!(tools.len(), expected.len());
    for (tool, name) in tools.iter().zip(expected) {
        assert_eq!(tool.name, name);
        assert_eq!(tool.input_schema.get("type").unwrap(), "object");
        assert_eq!(
            tool.input_schema.get("additionalProperties").unwrap(),
            false
        );
        assert!(tool.output_schema.is_some());
        let mutation = matches!(
            name,
            "create_session" | "delegate_task" | "resume_session" | "cancel_task" | "send_message"
        );
        assert_eq!(
            tool.annotations.as_ref().unwrap().read_only_hint,
            Some(!mutation)
        );
    }
    let send = tools.iter().find(|t| t.name == "send_message").unwrap();
    assert!(send.input_schema["properties"].get("sender").is_none());
}
