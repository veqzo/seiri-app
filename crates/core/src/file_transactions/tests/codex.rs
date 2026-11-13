use super::*;

fn store(f: &Fixture, vault: Arc<KeyVault>) -> FileTransactions {
    fs::create_dir_all(f.0.join("codex")).unwrap();
    FileTransactions::open_codex_with_keys(&f.0.join("seiri"), &f.0.join("codex"), vault).unwrap()
}
fn change(before: Option<&[u8]>, after: Option<&[u8]>) -> FileChange {
    FileChange {
        target: TargetFile::CodexMcpConfig,
        expected: before.map(<[u8]>::to_vec),
        replacement: after.map(<[u8]>::to_vec),
    }
}
fn crash(store: &FileTransactions) -> Pending {
    assert!(catch_unwind(AssertUnwindSafe(|| {
        let _ = store.apply_with(vec![change(Some(b"before"), Some(b"after"))], |_| {
            panic!("crash")
        });
    }))
    .is_err());
    store.pending().unwrap().unwrap()
}
fn pointer(f: &Fixture, pending: &Pending) {
    f.file(
        "seiri/activation-pending.json",
        serde_json::to_vec(pending).unwrap(),
    );
}

#[test]
fn exact_bytes_encrypted_sides_and_scope_bound_undo() {
    let f = Fixture::new();
    let vault = Arc::new(KeyVault::default());
    let store = store(&f, vault);
    let before = b"# unknown\r\ntoken = 'FAKE_BACKUP_SECRET'\0";
    f.file("codex/config.toml", before);
    let record = store
        .apply(vec![change(Some(before), Some(b"after"))])
        .unwrap();
    let path = f.record_path(&record.id);
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(path.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["version"], 8);
    assert_eq!(manifest["agent"], "codex");
    assert!(manifest.get("project").is_none());
    for side in ["before", "after"] {
        let bytes = fs::read(path.join(side).join("0.bin")).unwrap();
        assert!(bytes.starts_with(b"SEIRI-BK2"));
        assert!(!bytes.windows(18).any(|part| part == b"FAKE_BACKUP_SECRET"));
    }
    assert!(matches!(
        f.store().undo(&record.id),
        Err(TransactionError::Invalid)
    ));
    store.undo(&record.id).unwrap();
    assert_eq!(f.bytes("codex/config.toml"), before);
}

#[test]
fn absent_empty_delete_and_undo_remain_distinct() {
    let f = Fixture::new();
    let store = store(&f, Arc::new(KeyVault::default()));
    let created = store.apply(vec![change(None, Some(b""))]).unwrap();
    assert_eq!(f.bytes("codex/config.toml"), b"");
    store.undo(&created.id).unwrap();
    assert!(!f.0.join("codex/config.toml").exists());
    store.apply(vec![change(None, Some(b"data"))]).unwrap();
    let deleted = store.apply(vec![change(Some(b"data"), None)]).unwrap();
    assert!(!f.0.join("codex/config.toml").exists());
    store.undo(&deleted.id).unwrap();
    assert_eq!(f.bytes("codex/config.toml"), b"data");
}

#[test]
fn targets_and_legacy_journals_cannot_cross_agent_scopes() {
    let f = Fixture::new();
    let store = store(&f, Arc::new(KeyVault::default()));
    for target in [
        TargetFile::ActivationState,
        TargetFile::Instructions,
        TargetFile::Settings,
        TargetFile::McpConfig,
    ] {
        assert!(matches!(
            store.apply(vec![FileChange {
                target,
                expected: None,
                replacement: Some(vec![1])
            }]),
            Err(TransactionError::Invalid)
        ));
    }
    assert!(matches!(
        f.store().apply(vec![change(None, Some(b"unsafe"))]),
        Err(TransactionError::Invalid)
    ));
    let record = f
        .store()
        .apply(vec![f.change("safe", None, Some(b"old"))])
        .unwrap();
    assert!(matches!(
        store.undo(&record.id),
        Err(TransactionError::Invalid)
    ));
    let path = f.record_path(&record.id).join("manifest.json");
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    manifest["entries"][0]["target"] = serde_json::json!({"kind":"codexMcpConfig"});
    fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert!(matches!(
        f.store().undo(&record.id),
        Err(TransactionError::Invalid)
    ));
}

#[test]
fn pending_blocks_legacy_recovery_and_key_marker_reset() {
    let f = Fixture::new();
    let vault = Arc::new(KeyVault::default());
    let store = store(&f, vault.clone());
    f.file("codex/config.toml", b"before");
    crash(&store);
    let legacy =
        FileTransactions::open_with_keys(&f.0.join("seiri"), &f.0.join("claude"), vault.clone())
            .unwrap();
    assert!(matches!(
        legacy.pending_project(),
        Err(TransactionError::RecoveryRequired)
    ));
    assert!(matches!(
        legacy.recover(),
        Err(TransactionError::RecoveryRequired)
    ));
    assert!(matches!(
        legacy.apply(vec![f.change("safe", None, Some(b"x"))]),
        Err(TransactionError::RecoveryRequired)
    ));
    *vault.0.lock().unwrap() = None;
    assert_eq!(
        legacy.release_mcp_marker(),
        Err(TransactionError::RecoveryRequired)
    );
    assert!(f.0.join("seiri/backup-key-in-use").exists());
}

#[test]
fn recovery_rolls_back_only_known_bytes_and_wrong_identity_fails() {
    let f = Fixture::new();
    let store = store(&f, Arc::new(KeyVault::default()));
    f.file("codex/config.toml", b"before");
    let mut pending = crash(&store);
    f.file("codex/config.toml", b"external");
    assert!(matches!(
        store.recover(),
        Err(TransactionError::RecoveryRequired)
    ));
    assert_eq!(f.bytes("codex/config.toml"), b"external");
    f.file("codex/config.toml", b"after");
    let identity = pending.identity;
    pending.identity = Some((0, 0));
    pointer(&f, &pending);
    assert!(matches!(
        store.recover(),
        Err(TransactionError::RecoveryRequired)
    ));
    pending.identity = identity;
    pointer(&f, &pending);
    assert!(matches!(store.recover().unwrap(), Recovery::RolledBack(_)));
    assert_eq!(f.bytes("codex/config.toml"), b"before");
}

#[test]
fn flush_crash_cleans_only_exact_temporary_before_rollback() {
    let f = Fixture::new();
    let store = store(&f, Arc::new(KeyVault::default()));
    f.file("codex/config.toml", b"before");
    let pending = crash(&store);
    assert!(catch_unwind(AssertUnwindSafe(|| {
        let _ = store.write_codex_with(Some(b"after"), &Some(b"before".to_vec()), || {
            panic!("flush crash")
        });
    }))
    .is_err());
    let temporary =
        f.0.join("codex")
            .join(format!(".seiri-codex-{}.tmp", pending.id));
    assert_eq!(fs::read(&temporary).unwrap(), b"after");
    f.file("codex/.seiri-codex-unrelated.tmp", b"leave alone");
    f.file("codex/config.toml", b"after");
    store.recover().unwrap();
    assert!(!temporary.exists());
    assert_eq!(f.bytes("codex/config.toml"), b"before");
    assert_eq!(f.bytes("codex/.seiri-codex-unrelated.tmp"), b"leave alone");
}

#[test]
fn completed_recovery_clears_pointer_without_touching_config() {
    let f = Fixture::new();
    let store = store(&f, Arc::new(KeyVault::default()));
    f.file("codex/config.toml", b"before");
    let pending = crash(&store);
    f.file(
        &format!("seiri/backups/{}/activation/completed", pending.id),
        b"1",
    );
    f.file("codex/config.toml", b"external");
    assert!(matches!(store.recover().unwrap(), Recovery::Completed(_)));
    assert_eq!(f.bytes("codex/config.toml"), b"external");
}

#[test]
fn lost_key_release_is_explicit_repeatable_and_never_reads_live_config() {
    let f = Fixture::new();
    let vault = Arc::new(KeyVault::default());
    let store = store(&f, vault.clone());
    f.file("codex/config.toml", b"before");
    let pending = crash(&store);
    assert_eq!(
        store.release_codex_pending(false),
        Err(TransactionError::Invalid)
    );
    assert_eq!(
        store.release_codex_pending(true),
        Err(TransactionError::Conflict)
    );
    *vault.0.lock().unwrap() = None;
    assert!(matches!(
        store.recover_without_mcp(),
        Err(TransactionError::Invalid)
    ));
    assert!(store.has_pending().unwrap());
    assert!(matches!(
        store.recover(),
        Err(TransactionError::RecoveryRequired)
    ));
    fs::remove_file(f.0.join("codex/config.toml")).unwrap();
    fs::create_dir(f.0.join("codex/config.toml")).unwrap();
    store.release_codex_pending(true).unwrap();
    assert!(f.0.join("codex/config.toml").is_dir());
    assert!(f.0.join("seiri/backup-key-in-use").exists());
    store.release_codex_pending(true).unwrap();
    // Simulate interruption after RELEASED publication, before clearing pending.
    pointer(&f, &pending);
    assert!(matches!(store.recover().unwrap(), Recovery::Completed(_)));
    assert!(f.0.join("codex/config.toml").is_dir());
    *vault.0.lock().unwrap() = Some([9; 32]);
    assert!(matches!(
        store.undo(&pending.id),
        Err(TransactionError::Invalid)
    ));
}

#[test]
fn replaced_root_and_external_drift_block_apply_and_undo() {
    let f = Fixture::new();
    let vault = Arc::new(KeyVault::default());
    let transactions = store(&f, vault.clone());
    let record = transactions
        .apply(vec![change(None, Some(b"after"))])
        .unwrap();
    f.file("codex/config.toml", b"external");
    assert!(matches!(
        transactions.undo(&record.id),
        Err(TransactionError::Conflict)
    ));
    drop(transactions);
    fs::rename(f.0.join("codex"), f.0.join("moved")).unwrap();
    fs::create_dir(f.0.join("codex")).unwrap();
    let reopened = store(&f, vault);
    assert!(matches!(
        reopened.undo(&record.id),
        Err(TransactionError::Invalid)
    ));
    assert!(!f.0.join("codex/config.toml").exists());
}

#[test]
fn tampered_encrypted_sides_and_invalid_v8_scope_never_write() {
    let f = Fixture::new();
    let store = store(&f, Arc::new(KeyVault::default()));
    let record = store.apply(vec![change(None, Some(b"after"))]).unwrap();
    let path = f.record_path(&record.id);
    let original = fs::read(path.join("manifest.json")).unwrap();
    for (field, value) in [
        ("version", serde_json::json!(5)),
        ("agent", serde_json::json!(null)),
        ("identity", serde_json::json!([0, 0])),
        ("project", serde_json::json!("a".repeat(32))),
    ] {
        let mut manifest: serde_json::Value = serde_json::from_slice(&original).unwrap();
        manifest[field] = value;
        fs::write(
            path.join("manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        assert!(matches!(
            store.undo(&record.id),
            Err(TransactionError::Invalid)
        ));
    }
    fs::write(path.join("manifest.json"), original).unwrap();
    fs::write(path.join("after/0.bin"), b"truncated").unwrap();
    assert!(matches!(
        store.undo(&record.id),
        Err(TransactionError::Invalid)
    ));
    assert_eq!(f.bytes("codex/config.toml"), b"after");
}

#[test]
fn hardlinked_config_and_temporary_are_rejected() {
    let f = Fixture::new();
    let store = store(&f, Arc::new(KeyVault::default()));
    f.file("codex/config.toml", b"before");
    fs::hard_link(f.0.join("codex/config.toml"), f.0.join("other")).unwrap();
    assert!(matches!(
        store.apply(vec![change(Some(b"before"), Some(b"after"))]),
        Err(TransactionError::Invalid)
    ));
    fs::remove_file(f.0.join("other")).unwrap();
    let pending = crash(&store);
    let temp =
        f.0.join("codex")
            .join(format!(".seiri-codex-{}.tmp", pending.id));
    fs::hard_link(f.0.join("codex/config.toml"), &temp).unwrap();
    assert!(store.recover().is_err());
    assert!(temp.exists());
    assert!(store.has_pending().unwrap());
}

#[cfg(unix)]
#[test]
fn unix_root_swap_symlinks_and_owner_only_files() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let f = Fixture::new();
    let store = store(&f, Arc::new(KeyVault::default()));
    store.apply(vec![change(None, Some(b"before"))]).unwrap();
    assert_eq!(
        fs::metadata(f.0.join("codex/config.toml"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    fs::rename(f.0.join("codex"), f.0.join("moved")).unwrap();
    fs::create_dir(f.0.join("codex")).unwrap();
    assert!(matches!(
        store.apply(vec![change(None, Some(b"unsafe"))]),
        Err(TransactionError::Conflict)
    ));
    fs::remove_dir(f.0.join("codex")).unwrap();
    symlink(f.0.join("moved"), f.0.join("codex")).unwrap();
    assert!(store.read(&TargetFile::CodexMcpConfig).is_err());
    fs::remove_file(f.0.join("codex")).unwrap();
    fs::rename(f.0.join("moved"), f.0.join("codex")).unwrap();
    fs::remove_file(f.0.join("codex/config.toml")).unwrap();
    symlink("missing", f.0.join("codex/config.toml")).unwrap();
    assert!(matches!(
        store.read(&TargetFile::CodexMcpConfig),
        Err(TransactionError::Invalid)
    ));
    fs::remove_file(f.0.join("codex/config.toml")).unwrap();
    f.file("codex/config.toml", b"before");
    let pending = crash(&store);
    let temporary =
        f.0.join("codex")
            .join(format!(".seiri-codex-{}.tmp", pending.id));
    symlink("missing", &temporary).unwrap();
    assert!(store.recover().is_err());
    assert!(temporary.symlink_metadata().unwrap().is_symlink());
}

#[cfg(windows)]
#[test]
fn junction_config_and_root_are_rejected_without_following() {
    let f = Fixture::new();
    let vault = Arc::new(KeyVault::default());
    let store = store(&f, vault.clone());
    fs::create_dir(f.0.join("outside")).unwrap();
    junction::create(f.0.join("outside"), f.0.join("codex/config.toml")).unwrap();
    assert!(store.apply(vec![change(None, Some(b"unsafe"))]).is_err());
    junction::delete(f.0.join("codex/config.toml")).unwrap();
    fs::remove_dir(f.0.join("codex/config.toml")).unwrap();
    drop(store);
    fs::remove_dir(f.0.join("codex")).unwrap();
    junction::create(f.0.join("outside"), f.0.join("codex")).unwrap();
    assert!(
        FileTransactions::open_codex_with_keys(&f.0.join("seiri"), &f.0.join("codex"), vault)
            .is_err()
    );
    junction::delete(f.0.join("codex")).unwrap();
    assert!(fs::read_dir(f.0.join("outside")).unwrap().next().is_none());
}

#[test]
fn limits_stale_plans_and_missing_key_do_not_publish_pending() {
    let f = Fixture::new();
    let vault = Arc::new(KeyVault::default());
    let store = store(&f, vault.clone());
    assert!(matches!(
        store.apply(vec![change(None, Some(&vec![0; 1024 * 1024 + 1]))]),
        Err(TransactionError::Limit)
    ));
    f.file("codex/config.toml", vec![0; 1024 * 1024 + 1]);
    assert!(matches!(
        store.apply(vec![change(None, Some(b"unsafe"))]),
        Err(TransactionError::Limit)
    ));
    f.file("codex/config.toml", b"external");
    assert!(matches!(
        store.apply(vec![change(None, Some(b"unsafe"))]),
        Err(TransactionError::Conflict)
    ));
    store
        .apply(vec![change(Some(b"external"), Some(b"after"))])
        .unwrap();
    *vault.0.lock().unwrap() = None;
    assert!(matches!(
        store.apply(vec![change(Some(b"after"), Some(b"new"))]),
        Err(TransactionError::Keyring)
    ));
    assert!(vault.0.lock().unwrap().is_none());
    assert!(!store.has_pending().unwrap());
    assert_eq!(f.bytes("codex/config.toml"), b"after");
}
