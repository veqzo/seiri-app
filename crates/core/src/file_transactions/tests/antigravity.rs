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
    fs::create_dir(f.0.join("antigravity/nested")).unwrap();
    assert!(AntigravityRoots::capture(
        &f.0.join("seiri"),
        &f.0.join("antigravity"),
        &f.0.join("antigravity/nested"),
        &f.0.join("codex"),
        &f.0.join("agents"),
        &f.0.join("home"),
    )
    .is_err());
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
fn antigravity_pending_blocks_other_scope_writes_and_recovery() {
    let f = fixture();
    let identity = folder_identity(&safe_fs::open_root(&f.0.join("antigravity")).unwrap()).unwrap();
    let pointer = serde_json::to_vec(&serde_json::json!({
        "agent": "antigravity", "id": "1-2-3", "identity": identity
    }))
    .unwrap();
    f.file("seiri/activation-pending.json", &pointer);
    let store = f.store();
    assert!(store.has_pending().unwrap());
    assert!(store
        .apply(vec![f.change("example", None, Some(b"new"))])
        .is_err());
    assert!(store.recover().is_err());
    assert_eq!(f.bytes("seiri/activation-pending.json"), pointer);
    assert!(!f.0.join("claude/commands/example.md").exists());

    f.file("seiri/backup-key-in-use", b"1");
    let vault = Arc::new(KeyVault::default());
    assert!(crate::activation_apply::release_mcp_with_vault(
        &f.0.join("seiri"),
        &f.0.join("claude"),
        true,
        vault.clone(),
    )
    .is_err());
    assert!(crate::activation_apply::release_mcp_coordinated_with_vault(
        &f.0.join("seiri"),
        &f.0.join("claude"),
        &f.0.join("codex"),
        &f.0.join("agents"),
        &f.0.join("home"),
        true,
        vault,
    )
    .is_err());
    assert_eq!(f.bytes("seiri/backup-key-in-use"), b"1");
    assert_eq!(f.bytes("seiri/activation-pending.json"), pointer);
}

#[test]
fn antigravity_pending_requires_a_bound_root_and_no_other_scope() {
    let f = fixture();
    let store = f.store();
    for pointer in [
        serde_json::json!({"agent": "antigravity", "id": "1-2-3"}),
        serde_json::json!({"agent": "antigravity", "id": "1-2-3", "identity": [1, 2], "project": "p"}),
        serde_json::json!({"agent": "antigravity", "id": "../bad", "identity": [1, 2]}),
        serde_json::json!({"agent": "antigravity", "id": "1-2-3", "identity": [1, 2], "skill_root": {"agents": [3, 4], "skills": null}}),
    ] {
        f.file(
            "seiri/activation-pending.json",
            serde_json::to_vec(&pointer).unwrap(),
        );
        assert!(store.has_pending().is_err());
        assert!(store.recover().is_err());
    }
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
    let wrong_side = ConfigBackupContext {
        side: ConfigBackupSide::Before,
        ..context
    };
    let sealed = wrong_side.seal(&[7; 32], b"").unwrap();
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
    f.file(
        &format!("{path}/manifest.json"),
        manifest(9, "antigravityMcpConfig"),
    );
    fs::rename(f.0.join("antigravity"), f.0.join("old-antigravity")).unwrap();
    fs::create_dir(f.0.join("antigravity")).unwrap();
    assert!(binding.read_archive_side(id, true, &[7; 32]).is_err());
}

#[test]
fn archive_rejects_unbound_or_malformed_manifests() {
    let f = fixture();
    let binding = roots(&f);
    let id = "1-2-3";
    let identity = folder_identity(&safe_fs::open_root(&f.0.join("antigravity")).unwrap()).unwrap();
    let entry = serde_json::json!({
        "target": {"kind": "antigravityMcpConfig"}, "before": null, "after": null
    });
    let valid = serde_json::json!({
        "version": 9, "agent": "antigravity", "identity": identity, "id": id,
        "entries": [entry.clone()]
    });
    f.file(
        "seiri/backups/1-2-3/activation/manifest.json",
        serde_json::to_vec(&valid).unwrap(),
    );
    assert!(binding
        .read_archive_side(id, true, &[7; 32])
        .unwrap()
        .is_none());
    let mut cases = Vec::new();
    let mut wrong_root = valid.clone();
    wrong_root["identity"] = serde_json::json!([identity.0.wrapping_add(1), identity.1]);
    cases.push(wrong_root);
    let mut wrong_id = valid.clone();
    wrong_id["id"] = serde_json::json!("4-5-6");
    cases.push(wrong_id);
    let mut wrong_agent = valid.clone();
    wrong_agent["agent"] = serde_json::json!("codex");
    cases.push(wrong_agent);
    let mut multiple = valid.clone();
    multiple["entries"] = serde_json::json!([entry.clone(), entry]);
    cases.push(multiple);
    let mut oversized = valid;
    oversized["entries"][0]["after"] = serde_json::json!(1024 * 1024 + 1);
    cases.push(oversized);
    for case in cases {
        f.file(
            "seiri/backups/1-2-3/activation/manifest.json",
            serde_json::to_vec(&case).unwrap(),
        );
        assert!(binding.read_archive_side(id, true, &[7; 32]).is_err());
    }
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
