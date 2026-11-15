//! Synthetic roots only.
use super::*;

fn roots(f: &Fixture) -> AntigravityRoots {
    AntigravityRoots::capture(
        &f.0.join("seiri"),
        &f.0.join("antigravity"),
        &f.0.join("claude"),
        &f.0.join("codex"),
        &f.0.join("agents"),
        &f.0.join("home"),
    )
    .unwrap()
}

fn fixture() -> Fixture {
    let f = Fixture::new();
    for path in ["antigravity", "codex", "agents", "home"] {
        fs::create_dir(f.0.join(path)).unwrap();
    }
    f
}

#[test]
fn snapshots_distinguish_absent_empty_and_replaced_root() {
    let f = fixture();
    let binding = roots(&f);
    assert!(binding.read_config().unwrap().is_none());
    f.file("antigravity/mcp_config.json", b"");
    assert!(binding.read_config().unwrap().unwrap().is_empty());
    f.file("antigravity/mcp_config.json", b"synthetic secret");
    assert_eq!(
        binding.read_config().unwrap().unwrap().as_slice(),
        b"synthetic secret"
    );
    fs::rename(f.0.join("antigravity"), f.0.join("old")).unwrap();
    fs::create_dir(f.0.join("antigravity")).unwrap();
    assert!(binding.read_config().is_err());
}

#[test]
fn roots_reject_overlap_and_home_identity() {
    let f = fixture();
    let capture = |agent: &Path| {
        AntigravityRoots::capture(
            &f.0.join("seiri"),
            agent,
            &f.0.join("claude"),
            &f.0.join("codex"),
            &f.0.join("agents"),
            &f.0.join("home"),
        )
    };
    assert!(capture(&f.0.join("home")).is_err());
    assert!(capture(&f.0).is_err());
    fs::create_dir(f.0.join("codex/nested")).unwrap();
    assert!(capture(&f.0.join("codex/nested")).is_err());
}

#[test]
fn oversized_config_fails_closed() {
    let f = fixture();
    let binding = roots(&f);
    f.file("antigravity/mcp_config.json", vec![0; 1024 * 1024 + 1]);
    assert!(matches!(
        binding.read_config(),
        Err(TransactionError::Limit)
    ));
}

#[test]
fn archive_side_is_scoped_and_authenticated_without_plaintext_copies() {
    use crate::backup_crypto::{ConfigBackupContext, ConfigBackupSide, ConfigBackupTarget};
    let f = fixture();
    let binding = roots(&f);
    let id = "1-2-3";
    let path = "seiri/backups/1-2-3/activation";
    let identity = folder_identity(&safe_fs::open_root(&f.0.join("antigravity")).unwrap()).unwrap();
    let manifest = |version, target| {
        serde_json::to_vec(&serde_json::json!({
            "version": version, "agent": "antigravity", "identity": identity, "id": id,
            "entries": [{ "target": {"kind": target}, "before": null, "after": 0 }]
        }))
        .unwrap()
    };
    f.file(
        &format!("{path}/manifest.json"),
        manifest(9, "antigravityMcpConfig"),
    );
    let context = ConfigBackupContext {
        target: ConfigBackupTarget::AntigravityMcp,
        transaction: id,
        entry_index: 0,
        side: ConfigBackupSide::After,
    };
    let sealed = context.seal(&[7; 32], b"").unwrap();
    f.file(&format!("{path}/after/0.bin"), sealed.as_slice());
    assert!(binding
        .read_archive_side(id, true, &[7; 32])
        .unwrap()
        .is_none());
    assert!(binding
        .read_archive_side(id, false, &[7; 32])
        .unwrap()
        .unwrap()
        .is_empty());
    assert!(binding.read_archive_side(id, false, &[8; 32]).is_err());
    let wrong_target = ConfigBackupContext {
        target: ConfigBackupTarget::CodexMcp,
        ..context
    };
    let sealed = wrong_target.seal(&[7; 32], b"").unwrap();
    f.file(&format!("{path}/after/0.bin"), sealed.as_slice());
    assert!(binding.read_archive_side(id, false, &[7; 32]).is_err());
    assert!(f.store().archive(id, false).is_err());
    f.file(
        &format!("{path}/manifest.json"),
        manifest(8, "antigravityMcpConfig"),
    );
    assert!(binding.read_archive_side(id, false, &[7; 32]).is_err());
    f.file(
        &format!("{path}/manifest.json"),
        manifest(9, "codexMcpConfig"),
    );
    assert!(binding.read_archive_side(id, false, &[7; 32]).is_err());
}

#[test]
#[cfg(unix)]
fn links_and_hard_links_are_rejected() {
    use std::os::unix::fs::symlink;
    let f = fixture();
    let binding = roots(&f);
    f.file("other", b"synthetic");
    fs::hard_link(f.0.join("other"), f.0.join("antigravity/mcp_config.json")).unwrap();
    assert!(binding.read_config().is_err());
    fs::remove_file(f.0.join("antigravity/mcp_config.json")).unwrap();
    symlink(f.0.join("other"), f.0.join("antigravity/mcp_config.json")).unwrap();
    assert!(binding.read_config().is_err());
}
