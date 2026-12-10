use std::process::Command;

#[test]
fn storage_selection_is_explicit_and_unsupported_backends_do_not_initialize_state() {
    let output = Command::new(env!("CARGO_BIN_EXE_bridge"))
        .args(["--storage", "sqlite", "storage-capabilities"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["backend"], "sqlite");
    assert!(
        value["operations"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("send_message_with_credential"))
    );
    for backend in ["postgres", "discourse", "typo"] {
        let output = Command::new(env!("CARGO_BIN_EXE_bridge"))
            .args([
                "init",
                "--storage",
                backend,
                "--config",
                "/nonexistent/setup.json",
            ])
            .output()
            .unwrap();
        assert!(!output.status.success());
        let value: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(value["error"]["code"], "unsupported_operation");
        assert!(output.stdout.is_empty());
    }
}
