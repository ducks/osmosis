#![cfg(unix)]
use bridge_protocol::{PrincipalId, ServiceId, WorkspaceId};
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, path::Path, process::Command};

fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_bridge"))
        .args(args)
        .output()
        .unwrap()
}
fn write(path: &Path, value: Value) {
    std::fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
}

#[test]
fn connection_reuses_runtime_and_rejects_mismatch_without_leaking_helper_output() {
    let dir = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let root = dir.path();
    let owner = PrincipalId::new();
    let workspace = WorkspaceId::new();
    let service = ServiceId::new();
    let setup = root.join("setup.json");
    write(
        &setup,
        json!({"state":"state.sqlite","workspace_root":root,"mailboxes":{
        "owner":owner,"workspace_id":workspace,"services":[{"id":service,"name":"Test mailbox"}]}}),
    );
    assert!(
        run(&["init", "--config", setup.to_str().unwrap()])
            .status
            .success()
    );
    let scope = root.join("scope.json");
    write(
        &scope,
        json!({"owner":owner,"workspace_id":workspace,"service_id":service,"send_to":null,"can_read":true,"expires_ms":4102444800000_i64}),
    );
    assert!(
        run(&[
            "credentials",
            "issue",
            "--state",
            root.join("state.sqlite").to_str().unwrap(),
            "--scope",
            scope.to_str().unwrap(),
            "--out",
            root.join("mailbox.secret").to_str().unwrap()
        ])
        .status
        .success()
    );
    let mailbox = root.join("mailbox.json");
    write(
        &mailbox,
        json!({"state":"state.sqlite","credential_file":"mailbox.secret"}),
    );
    let secret = root.join("runtime.secret");
    std::fs::write(&secret, "NEVER_PRINT_THIS_KEY").unwrap();
    std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600)).unwrap();
    let helper = root.join("helper");
    std::fs::write(&helper,r#"#!/usr/bin/env python3
import sys,json,pathlib
p=pathlib.Path(__file__).parent
a=sys.argv[1:]
if (p/'fail').exists():
 print('NEVER_PRINT_THIS_KEY',file=sys.stderr);sys.exit(2)
if a[:2]==['runtimes','status']:
 if not (p/'runtime.json').exists():
  print('alias test is not known; run create or connect first',file=sys.stderr);sys.exit(1)
 print((p/'runtime.json').read_text())
elif a[:2]==['runtimes','connect']:
 def v(k):return a[a.index(k)+1]
 assert v('--runtime-api-key').startswith('file:')
 assert 'NEVER_PRINT_THIS_KEY' not in ' '.join(a)
 if '--tunnel-id' in a:
  assert '--admin-key' not in a
 else:
  assert v('--admin-key').startswith('file:')
  assert v('--organization-id')=='org_test'
  assert v('--workspace-id')=='ws_test'
 with (p/'connects').open('a') as f:f.write('connect\n')
 r=dict(alias=v('--alias'),process_running=True,healthy=True,ready=True,
  process=dict(target_kind='command',target_value=v('--mcp-command'),profile_name=v('--profile'),profile_dir=v('--profile-dir'),tunnel_id=v('--tunnel-id') if '--tunnel-id' in a else 'tunnel_created'),
  log_tail='NEVER_PRINT_THIS_KEY')
 (p/'runtime.json').write_text(json.dumps(r));print(json.dumps(r))
else:sys.exit(2)
"#).unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700)).unwrap();
    let config = root.join("connect.json");
    let mut settings = json!({"tunnel_client":helper,"bridge_binary":env!("CARGO_BIN_EXE_bridge"),"mailbox_config":mailbox,
        "runtime_key_file":secret,"profile_dir":root.join("profiles"),"alias":"test","tunnel_id":"tunnel_test"});
    write(&config, settings.clone());
    // Check cannot provision even when the alias does not exist.
    assert!(
        !run(&[
            "connect",
            "chatgpt",
            "--config",
            config.to_str().unwrap(),
            "--check"
        ])
        .status
        .success()
    );
    assert!(!root.join("connects").exists());
    for _ in 0..2 {
        let output = run(&["connect", "chatgpt", "--config", config.to_str().unwrap()]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!String::from_utf8_lossy(&output.stdout).contains("NEVER_PRINT"));
        let result: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(result["runtime_ready"], true);
        assert_eq!(result["chatgpt_verified"], false);
    }
    assert_eq!(
        std::fs::read_to_string(root.join("connects")).unwrap(),
        "connect\n"
    );
    settings["tunnel_id"] = json!("tunnel_different");
    write(&config, settings.clone());
    assert!(
        !run(&["connect", "chatgpt", "--config", config.to_str().unwrap()])
            .status
            .success()
    );
    assert_eq!(
        std::fs::read_to_string(root.join("connects")).unwrap(),
        "connect\n"
    );
    // Unknown helper errors are not interpreted as missing resources.
    std::fs::write(root.join("fail"), "").unwrap();
    let output = run(&["connect", "chatgpt", "--config", config.to_str().unwrap()]);
    assert!(!output.status.success());
    assert!(!String::from_utf8_lossy(&output.stderr).contains("NEVER_PRINT"));
    assert_eq!(
        std::fs::read_to_string(root.join("connects")).unwrap(),
        "connect\n"
    );
    // An invalid credential file fails before helper execution.
    std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o644)).unwrap();
    let output = run(&["connect", "chatgpt", "--config", config.to_str().unwrap()]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("private"));
    // Provisioning is explicit and passes references, never key contents.
    std::fs::remove_file(root.join("fail")).unwrap();
    std::fs::remove_file(root.join("runtime.json")).unwrap();
    std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600)).unwrap();
    settings.as_object_mut().unwrap().remove("tunnel_id");
    write(&config, settings.clone());
    assert!(
        !run(&["connect", "chatgpt", "--config", config.to_str().unwrap()])
            .status
            .success()
    );
    settings["admin_key_file"] = json!(secret);
    settings["organization_ids"] = json!(["org_test"]);
    settings["workspace_ids"] = json!(["ws_test"]);
    write(&config, settings);
    let output = run(&["connect", "chatgpt", "--config", config.to_str().unwrap()]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!String::from_utf8_lossy(&output.stdout).contains("NEVER_PRINT"));
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["tunnel_id"], "tunnel_created");
}
