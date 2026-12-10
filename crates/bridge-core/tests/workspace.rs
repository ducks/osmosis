#![cfg(target_os = "linux")]
use bridge_core::workspace::{MAX_ARTIFACT_BYTES, WorkspaceRoot};
use std::{fs, os::unix::fs::symlink, path::Path};
#[test]
fn traversal_symlinks_hardlinks_and_nonregular_files_are_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    let secret = temp.path().join("secret");
    fs::write(&secret, b"secret").unwrap();
    fs::write(workspace.join("safe"), b"safe").unwrap();
    symlink(&secret, workspace.join("link")).unwrap();
    symlink(temp.path(), workspace.join("directory-link")).unwrap();
    fs::hard_link(&secret, workspace.join("hardlink")).unwrap();
    rustix::fs::mkfifoat(
        rustix::fs::CWD,
        workspace.join("fifo"),
        rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
    )
    .unwrap();
    let root = WorkspaceRoot::open(&workspace).unwrap();
    assert_eq!(root.snapshot(Path::new("safe")).unwrap(), b"safe");
    for path in [
        "../secret",
        "link",
        "directory-link/secret",
        "hardlink",
        "fifo",
        ".",
        "",
        "/etc/passwd",
    ] {
        assert!(root.snapshot(Path::new(path)).is_err(), "accepted {path}");
    }
    assert!(root.snapshot(&secret).is_err());
}
#[test]
fn root_descriptor_remains_anchored_after_directory_replacement() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    fs::write(workspace.join("data"), b"original").unwrap();
    let root = WorkspaceRoot::open(&workspace).unwrap();
    fs::rename(&workspace, temp.path().join("moved")).unwrap();
    fs::create_dir(&workspace).unwrap();
    fs::write(workspace.join("data"), b"replacement").unwrap();
    assert_eq!(root.snapshot(Path::new("data")).unwrap(), b"original");
    assert_ne!(
        root.identity(),
        WorkspaceRoot::open(&workspace).unwrap().identity()
    );
}
#[test]
fn symlink_swap_never_exposes_external_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    let secret = temp.path().join("secret");
    fs::write(&secret, b"secret").unwrap();
    let root = WorkspaceRoot::open(&workspace).unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for _ in 0..500 {
                fs::write(workspace.join("new-file"), b"safe").unwrap();
                fs::rename(workspace.join("new-file"), workspace.join("slot")).unwrap();
                symlink(&secret, workspace.join("new-link")).unwrap();
                fs::rename(workspace.join("new-link"), workspace.join("slot")).unwrap();
            }
        });
        for _ in 0..1500 {
            if let Ok(bytes) = root.snapshot(Path::new("slot")) {
                assert_eq!(bytes, b"safe");
            }
        }
    });
}
#[test]
fn oversize_and_empty_files_have_explicit_behavior() {
    let temp = tempfile::tempdir().unwrap();
    fs::File::create(temp.path().join("large"))
        .unwrap()
        .set_len(MAX_ARTIFACT_BYTES as u64 + 1)
        .unwrap();
    fs::write(temp.path().join("empty"), b"").unwrap();
    let root = WorkspaceRoot::open(temp.path()).unwrap();
    assert!(root.snapshot(Path::new("large")).is_err());
    assert_eq!(root.snapshot(Path::new("empty")).unwrap(), Vec::<u8>::new());
}
