use bridge_protocol::*;
use serde_json::{Value, json};
use std::{
    path::Path,
    process::{Command, Output},
};
fn invoke(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bridge"))
        .args(args)
        .output()
        .unwrap()
}
fn ok(args: &[&str]) -> Vec<Value> {
    let output = invoke(args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}
fn save(path: &Path, value: &Value) {
    std::fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
}
#[tokio::test]
async fn operator_cli_runs_persistent_same_session_followups_without_native_overrides() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let fake = dir.path().join("codex-fixture.py");
    std::fs::write(&fake, include_str!("fixtures/local_codex.py")).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
    let owner = PrincipalId::new();
    let service = ServiceId::new();
    let workspace = WorkspaceId::new();
    let config_path = dir.path().join("config.json");
    let config = config_path.to_str().unwrap();
    let document = json!({"state":"state.sqlite","workspace_root":dir.path(),"codex":fake,"execution_scope":"local_operator_native_permissions","agent":{"owner":owner,"workspace_id":workspace,"services":[{"id":service,"name":"Local fixture"}]}});
    save(&config_path, &document);
    let mailbox_setup = dir.path().join("mailbox-setup.json");
    save(
        &mailbox_setup,
        &json!({"state":"state.sqlite","workspace_root":dir.path(),"mailboxes":{"owner":owner,"workspace_id":workspace,"services":[{"id":ServiceId::new(),"name":"Existing mailbox"}]}}),
    );
    ok(&["init", "--config", mailbox_setup.to_str().unwrap()]);
    ok(&["local", "init", "--config", config, "--existing-workspace"]);
    assert!(
        !invoke(&["local", "init", "--config", config, "--existing-workspace"])
            .status
            .success()
    );
    // Configure a real project route, then let the native fixture's completions publish automatically.
    let recipient = ServiceId::new();
    let updates_path = dir.path().join("updates.json");
    save(
        &updates_path,
        &json!({"state":"state.sqlite","owner":owner,"subscription":{"id":"results","workspace_id":workspace,"source_service":service,"recipient":recipient}}),
    );
    let updates_config = updates_path.to_str().unwrap();
    ok(&[
        "updates",
        "provision-recipient",
        "--config",
        updates_config,
        "--name",
        "Results",
    ]);
    assert!(
        !invoke(&[
            "updates",
            "provision-recipient",
            "--config",
            updates_config,
            "--name",
            "Replacement"
        ])
        .status
        .success()
    );

    assert_eq!(
        ok(&["updates", "configure", "--config", updates_config])[0]["enabled"],
        true
    );
    let session = json!(SessionId::new());
    let request_path = dir.path().join("request.json");
    let request = request_path.to_str().unwrap();
    let mut previous: Option<Value> = None;
    for index in 0..2 {
        let mut payload = json!({"session_id":session,"idempotency_key":format!("local-{index}"),"timeout_seconds":30,"context":{"schema_version":1,"id":BundleId::new(),"parent":null,"title":"Fixture","objective":"Never execute real actions","reference_material":[],"constraints":[],"decisions":[],"open_questions":[],"acceptance_criteria":[],"provenance":[],"artifacts":[]}});
        if let Some(parent) = &previous {
            payload["parent_task_id"] = parent.clone();
        }
        let body = json!({"operation":if index==0 {"delegate"}else{"resume"},"request":payload});
        save(&request_path, &body);
        let (receipt, result) = if index == 0 {
            let result = ok(&["local", "start", "--config", config, "--request", request]);
            assert_eq!(result[1]["state"], "dispatching");
            let receipt = result[0]["receipt"].clone();
            let retry = ok(&["local", "start", "--config", config, "--request", request]);
            assert_eq!(retry[0]["task_id"], receipt["task_id"]);
            assert_eq!(retry[0]["state"], "succeeded");
            let mut unrelated = body.clone();
            unrelated["request"]["idempotency_key"] = json!("not-a-retry");
            save(&request_path, &unrelated);
            assert!(
                !invoke(&["local", "start", "--config", config, "--request", request])
                    .status
                    .success()
            );
            save(&request_path, &body);
            (receipt, result)
        } else {
            let receipt =
                ok(&["local", "submit", "--config", config, "--request", request])[0].clone();
            let retry =
                ok(&["local", "submit", "--config", config, "--request", request])[0].clone();
            assert_eq!(receipt, retry);
            let result = ok(&[
                "local",
                "run",
                "--config",
                config,
                "--task",
                receipt["task_id"].as_str().unwrap(),
            ]);
            assert_eq!(result[0]["state"], "dispatching");
            (receipt, result)
        };
        let task = receipt["task_id"].as_str().unwrap();
        assert_eq!(result.last().unwrap()["receipt"]["state"], "succeeded");
        let persisted = ok(&["local", "inspect", "--config", config, "--task", task]);
        assert!(persisted[0].to_string().contains("Early fixture answer"));
        assert!(
            !invoke(&["local", "run", "--config", config, "--task", task])
                .status
                .success()
        );
        previous = Some(receipt["task_id"].clone());
    }
    let deliveries = ok(&["updates", "status", "--config", updates_config]);
    assert_eq!(deliveries[0]["published"], 2);
    assert_eq!(deliveries[0]["pending"], 0);
    let messages = ok(&[
        "messages",
        "list",
        "--state",
        dir.path().join("state.sqlite").to_str().unwrap(),
        "--principal",
        &owner.to_string(),
        "--workspace",
        &workspace.to_string(),
        "--recipient",
        &recipient.to_string(),
    ]);
    assert_eq!(messages[0]["items"].as_array().unwrap().len(), 2);
    assert_eq!(
        messages[0]["items"][1]["task_id"],
        previous.clone().unwrap()
    );
    assert!(
        messages[0]["items"][1]["body"]["payload"]["text"]
            .as_str()
            .unwrap()
            .contains("Early fixture answer")
    );
    assert!(messages[0]["items"][1]["sender_service"].is_null());
    assert_eq!(
        ok(&["updates", "run", "--config", updates_config])[0]["processed"],
        0
    );
    assert_eq!(
        ok(&["updates", "disable", "--config", updates_config])[0]["disabled"],
        true
    );
    assert_eq!(
        ok(&["updates", "configure", "--config", updates_config])[0]["enabled"],
        false
    );
    // Use the real CLI and store to attach and download an explicit snapshot.
    let task = previous.as_ref().unwrap().as_str().unwrap();
    let state_path = dir.path().join("state.sqlite");
    let state = state_path.to_str().unwrap();
    let owner_text = owner.to_string();
    let payload = vec![42u8; 300_000];
    std::fs::write(dir.path().join("result.bin"), &payload).unwrap();
    let capture = [
        "artifacts",
        "capture",
        "--state",
        state,
        "--principal",
        &owner_text,
        "--task",
        task,
        "--path",
        "result.bin",
    ];
    assert!(!invoke(&capture).status.success());
    ok(&[
        "artifacts",
        "set-permission",
        "--state",
        state,
        "--principal",
        &owner_text,
        "--workspace",
        &workspace.to_string(),
        "--service",
        &service.to_string(),
        "--enabled",
        "true",
    ]);
    let artifact = ok(&capture)[0].clone();
    assert_eq!(ok(&capture)[0]["id"], artifact["id"]);
    let list = ok(&[
        "artifacts",
        "list",
        "--state",
        state,
        "--principal",
        &owner_text,
        "--task",
        task,
    ]);
    assert_eq!(list[0]["items"].as_array().unwrap().len(), 1);
    let out = dir.path().join("download.bin");
    let out_text = out.to_str().unwrap();
    let get = [
        "artifacts",
        "get",
        "--state",
        state,
        "--principal",
        &owner_text,
        "--id",
        artifact["id"].as_str().unwrap(),
        "--out",
        out_text,
    ];
    ok(&get);
    assert_eq!(std::fs::read(&out).unwrap(), payload);
    assert_eq!(
        std::fs::metadata(&out).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(!invoke(&get).status.success());
    assert_eq!(std::fs::read(&out).unwrap(), payload);
    let output_link = dir.path().join("output-link.bin");
    std::os::unix::fs::symlink(&out, &output_link).unwrap();
    assert!(
        !invoke(&[
            "artifacts",
            "get",
            "--state",
            state,
            "--principal",
            &owner_text,
            "--id",
            artifact["id"].as_str().unwrap(),
            "--out",
            output_link.to_str().unwrap()
        ])
        .status
        .success()
    );
    assert_eq!(std::fs::read(&out).unwrap(), payload);
    let symlink = dir.path().join("link.bin");
    std::os::unix::fs::symlink(dir.path().join("result.bin"), &symlink).unwrap();
    assert!(
        !invoke(&[
            "artifacts",
            "capture",
            "--state",
            state,
            "--principal",
            &owner_text,
            "--task",
            task,
            "--path",
            "link.bin"
        ])
        .status
        .success()
    );
    ok(&[
        "artifacts",
        "set-permission",
        "--state",
        state,
        "--principal",
        &owner_text,
        "--workspace",
        &workspace.to_string(),
        "--service",
        &service.to_string(),
        "--enabled",
        "false",
    ]);
    std::fs::remove_file(&out).unwrap();
    assert!(!invoke(&get).status.success());
    assert!(!out.exists());
    let result = ok(&["local", "inspect", "--config", config, "--task", task]);
    assert_eq!(result[0]["result"]["artifacts"][0], artifact["id"]);
    let store = bridge_store::Store::open(&dir.path().join("state.sqlite"))
        .await
        .unwrap();
    let _guard = store.lock_runtime().unwrap();
    let previous = previous.as_ref().unwrap().as_str().unwrap();
    let busy = invoke(&["local", "run", "--config", config, "--task", previous]);
    assert!(!busy.status.success());
    assert!(String::from_utf8_lossy(&busy.stderr).contains("Another local runtime"));
    let mut changed = document.clone();
    changed["workspace_root"] = json!(dir.path().join("other"));
    std::fs::create_dir(dir.path().join("other")).unwrap();
    save(&config_path, &changed);
    let denied = invoke(&["local", "run", "--config", config, "--task", previous]);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("Workspace identity"));
    let calls = std::fs::read_to_string(fake.with_extension("calls")).unwrap();
    assert_eq!(
        calls
            .lines()
            .filter(|line| line.contains("\"method\": \"turn/start\""))
            .count(),
        2
    );
}
