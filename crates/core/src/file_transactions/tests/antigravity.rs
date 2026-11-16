//! Synthetic roots only. The Antigravity config is never a real file.
use super::*;
use crate::backup_crypto::{ConfigBackupContext, ConfigBackupSide, ConfigBackupTarget};

pub(super) const LIVE: &str = "antigravity/mcp_config.json";
pub(super) const POINTER: &str = "seiri/activation-pending.json";

pub(super) fn roots(f: &Fixture) -> AntigravityRoots {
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

pub(super) fn fixture() -> Fixture {
    let f = Fixture::new();
    for path in ["antigravity", "codex", "agents", "home"] {
        fs::create_dir(f.0.join(path)).unwrap();
    }
    f
}

pub(super) fn store(f: &Fixture, vault: &Arc<KeyVault>) -> FileTransactions {
    FileTransactions::open_antigravity_with_keys(roots(f), vault.clone()).unwrap()
}

pub(super) fn change(before: Option<&[u8]>, after: Option<&[u8]>) -> FileChange {
    FileChange {
        target: TargetFile::AntigravityMcpConfig,
        expected: before.map(<[u8]>::to_vec),
        replacement: after.map(<[u8]>::to_vec),
    }
}

/// Interrupts a transaction before its first write; the pending record stays.
pub(super) fn crash(
    store: &FileTransactions,
    before: Option<&[u8]>,
    after: Option<&[u8]>,
) -> Pending {
    assert!(catch_unwind(AssertUnwindSafe(|| {
        let _ = store.apply_with(vec![change(before, after)], |_| panic!("crash"));
    }))
    .is_err());
    store.pending().unwrap().unwrap()
}

fn identity(f: &Fixture) -> (u64, u64) {
    folder_identity(&safe_fs::open_root(&f.0.join("antigravity")).unwrap()).unwrap()
}

fn temporaries(f: &Fixture) -> Vec<String> {
    fs::read_dir(f.0.join("antigravity"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".seiri-antigravity-"))
        .collect()
}

#[test]
fn snapshots_distinguish_absent_empty_and_replaced_root() {
    let f = fixture();
    let binding = roots(&f);
    assert!(binding.read_config().unwrap().is_none());
    f.file(LIVE, b"");
    assert!(binding.read_config().unwrap().unwrap().is_empty());
    f.file(LIVE, b"synthetic secret");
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
fn oversized_config_fails_closed_on_read_and_before_any_record() {
    let f = fixture();
    let binding = roots(&f);
    f.file(LIVE, vec![0; 1024 * 1024 + 1]);
    assert!(matches!(
        binding.read_config(),
        Err(TransactionError::Limit)
    ));
    let store = store(&f, &Arc::default());
    assert_eq!(
        store.read(&TargetFile::AntigravityMcpConfig).err(),
        Some(TransactionError::Limit)
    );
    fs::remove_file(f.0.join(LIVE)).unwrap();
    let oversized = vec![1; 1024 * 1024 + 1];
    assert_eq!(
        store.apply(vec![change(None, Some(&oversized))]).err(),
        Some(TransactionError::Limit)
    );
    assert!(!f.0.join("seiri/backups").exists());
    assert!(!f.0.join(LIVE).exists());
}

#[test]
fn opening_a_scope_rechecks_the_bound_roots() {
    let f = fixture();
    let binding = roots(&f);
    fs::rename(f.0.join("antigravity"), f.0.join("old")).unwrap();
    fs::create_dir(f.0.join("antigravity")).unwrap();
    assert!(matches!(
        FileTransactions::open_antigravity_with_keys(binding, Arc::<KeyVault>::default()),
        Err(TransactionError::Conflict)
    ));
}

#[test]
fn version_nine_record_is_encrypted_scoped_and_leaks_no_path_or_secret() {
    let f = fixture();
    let vault = Arc::new(KeyVault::default());
    let store = store(&f, &vault);
    let secret: &[u8] = b"{\"synthetic\":\"token-value\"}";
    let record = store.apply(vec![change(None, Some(secret))]).unwrap();
    assert_eq!(f.bytes(LIVE), secret);
    let dir = f.record_path(&record.id);
    let manifest = fs::read_to_string(dir.join("manifest.json")).unwrap();
    let value: serde_json::Value = serde_json::from_str(&manifest).unwrap();
    assert_eq!(value["version"], 9);
    assert_eq!(value["agent"], "antigravity");
    assert_eq!(value["identity"], serde_json::json!(identity(&f)));
    assert_eq!(value["entries"].as_array().unwrap().len(), 1);
    assert_eq!(
        value["entries"][0]["target"]["kind"],
        "antigravityMcpConfig"
    );
    assert!(value.get("project").is_none() && value.get("skill_root").is_none());
    assert!(!manifest.contains(f.0.to_str().unwrap()) && !manifest.contains("token-value"));
    assert!(!dir.join("before/0.bin").exists(), "absent stays absent");
    let sealed = fs::read(dir.join("after/0.bin")).unwrap();
    assert_eq!(sealed.len(), secret.len() + OVERHEAD);
    assert!(!sealed.windows(secret.len()).any(|part| part == secret));
}

#[test]
fn pointer_binds_the_scope_and_never_holds_a_path() {
    let f = fixture();
    let vault = Arc::new(KeyVault::default());
    let store = store(&f, &vault);
    f.file(LIVE, b"before");
    let pending = crash(&store, Some(b"before"), Some(b"after"));
    assert!(pending.agent == Some(TransactionAgent::Antigravity));
    assert_eq!(pending.identity, Some(identity(&f)));
    assert!(pending.project.is_none() && pending.skill_root.is_none());
    let pointer = fs::read_to_string(f.0.join(POINTER)).unwrap();
    assert!(pointer.contains("\"antigravity\"") && !pointer.contains(f.0.to_str().unwrap()));
    for invalid in [
        Pending {
            project: Some("project".into()),
            ..pending_copy(&pending)
        },
        Pending {
            identity: None,
            ..pending_copy(&pending)
        },
        Pending {
            skill_root: Some(SkillRootBinding {
                agents: (1, 1),
                skills: None,
            }),
            ..pending_copy(&pending)
        },
    ] {
        f.file(POINTER, serde_json::to_vec(&invalid).unwrap());
        assert_eq!(
            store.pending().err(),
            Some(TransactionError::RecoveryRequired)
        );
    }
}

fn pending_copy(pending: &Pending) -> Pending {
    Pending {
        skill_root: None,
        agent: pending.agent,
        id: pending.id.clone(),
        project: None,
        identity: pending.identity,
    }
}

#[test]
fn claude_codex_and_antigravity_scopes_reject_each_others_targets_and_versions() {
    let f = fixture();
    let vault = Arc::new(KeyVault::default());
    let agy = store(&f, &vault);
    let record = agy.apply(vec![change(None, Some(b"{}"))]).unwrap();
    let claude =
        FileTransactions::open_with_keys(&f.0.join("seiri"), &f.0.join("claude"), vault.clone())
            .unwrap();
    let codex = FileTransactions::open_codex_with_keys(
        &f.0.join("seiri"),
        &f.0.join("codex"),
        vault.clone(),
    )
    .unwrap();
    let target = TargetFile::AntigravityMcpConfig;
    for foreign in [&claude, &codex, &f.store()] {
        assert_eq!(foreign.read(&target).err(), Some(TransactionError::Invalid));
        assert_eq!(
            foreign.apply(vec![change(None, Some(b"{}"))]).err(),
            Some(TransactionError::Invalid)
        );
        assert!(foreign.archive(&record.id, false).is_err());
    }
    for other in [
        TargetFile::McpConfig,
        TargetFile::CodexMcpConfig,
        TargetFile::Settings,
        TargetFile::Command { name: "x".into() },
    ] {
        assert_eq!(agy.read(&other).err(), Some(TransactionError::Invalid));
    }
    let manifest_path = f.record_path(&record.id).join("manifest.json");
    let original = fs::read_to_string(&manifest_path).unwrap();
    let edits = [
        ("\"version\":9", "\"version\":8"),
        ("\"antigravityMcpConfig\"", "\"codexMcpConfig\""),
        ("\"agent\":\"antigravity\"", "\"agent\":\"codex\""),
    ];
    for (from, to) in edits {
        assert!(original.contains(from));
        fs::write(&manifest_path, original.replace(from, to)).unwrap();
        assert!(agy.archive(&record.id, false).is_err());
    }
    fs::write(
        &manifest_path,
        original.replacen(
            &format!("\"identity\":[{},", identity(&f).0),
            "\"identity\":[0,",
            1,
        ),
    )
    .unwrap();
    assert!(agy.archive(&record.id, false).is_err());
    fs::write(&manifest_path, &original).unwrap();
    assert!(agy.archive(&record.id, false).is_ok());
}

#[test]
fn a_side_sealed_for_another_agent_target_fails_authentication() {
    let f = fixture();
    let vault = Arc::new(KeyVault::default());
    let store = store(&f, &vault);
    f.file(LIVE, b"a");
    let record = store.apply(vec![change(Some(b"a"), Some(b"b"))]).unwrap();
    let side = |target| {
        ConfigBackupContext {
            target,
            transaction: &record.id,
            entry_index: 0,
            side: ConfigBackupSide::After,
        }
        .seal(&[9; 32], b"b")
        .unwrap()
    };
    let path = f.record_path(&record.id).join("after/0.bin");
    fs::write(&path, side(ConfigBackupTarget::CodexMcp).as_slice()).unwrap();
    assert_eq!(
        store.undo(&record.id).err(),
        Some(TransactionError::Invalid)
    );
    fs::write(&path, side(ConfigBackupTarget::AntigravityMcp).as_slice()).unwrap();
    assert!(store.undo(&record.id).is_ok());
}

#[test]
fn absent_and_empty_are_distinct_and_undo_restores_exact_bytes() {
    let f = fixture();
    let vault = Arc::new(KeyVault::default());
    let store = store(&f, &vault);
    f.file(LIVE, b"first");
    let emptied = store
        .apply(vec![change(Some(b"first"), Some(b""))])
        .unwrap();
    assert_eq!(f.bytes(LIVE), b"");
    assert_eq!(
        store.read(&TargetFile::AntigravityMcpConfig).unwrap(),
        Some(Vec::new())
    );
    let sealed = f.record_path(&emptied.id).join("after/0.bin");
    assert_eq!(fs::read(sealed).unwrap().len(), OVERHEAD);
    assert!(matches!(
        store.apply(vec![change(None, Some(b"x"))]),
        Err(TransactionError::Conflict)
    ));
    store.undo(&emptied.id).unwrap();
    assert_eq!(f.bytes(LIVE), b"first");
    assert!(temporaries(&f).is_empty());
}

#[test]
fn a_stale_expectation_or_no_op_creates_no_backup() {
    let f = fixture();
    let store = store(&f, &Arc::default());
    f.file(LIVE, b"live");
    assert_eq!(
        store
            .apply(vec![change(Some(b"other"), Some(b"new"))])
            .err(),
        Some(TransactionError::Conflict)
    );
    assert_eq!(
        store
            .apply(vec![change(Some(b"live"), Some(b"live"))])
            .err(),
        Some(TransactionError::NoChanges)
    );
    assert!(!f.0.join("seiri/backups").exists());
    assert!(!f.0.join("seiri/backup-key-in-use").exists());
    assert_eq!(f.bytes(LIVE), b"live");
}

#[test]
#[cfg(unix)]
fn published_config_is_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let f = fixture();
    let store = store(&f, &Arc::default());
    f.file(LIVE, b"a");
    store.apply(vec![change(Some(b"a"), Some(b"b"))]).unwrap();
    let mode = fs::metadata(f.0.join(LIVE)).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn removal_and_undo_to_absent_fail_closed_without_a_record_or_mutation() {
    let f = fixture();
    let vault = Arc::new(KeyVault::default());
    let store = store(&f, &vault);
    let created = store.apply(vec![change(None, Some(b"created"))]).unwrap();
    let records = || fs::read_dir(f.0.join("seiri/backups")).unwrap().count();
    assert_eq!(records(), 1);
    assert_eq!(
        store.undo(&created.id).err(),
        Some(TransactionError::Conflict)
    );
    assert_eq!(
        store.apply(vec![change(Some(b"created"), None)]).err(),
        Some(TransactionError::Conflict)
    );
    assert_eq!(f.bytes(LIVE), b"created");
    assert_eq!(records(), 1);
    assert!(!f.0.join(POINTER).exists());
    assert!(temporaries(&f).is_empty());
}

#[test]
fn a_direct_removal_write_fails_closed_even_with_a_pending_record() {
    let f = fixture();
    let store = store(&f, &Arc::default());
    f.file(LIVE, b"before");
    crash(&store, Some(b"before"), Some(b"after"));
    assert_eq!(
        store
            .write(
                &TargetFile::AntigravityMcpConfig,
                None,
                &Some(b"before".to_vec())
            )
            .err(),
        Some(TransactionError::Conflict)
    );
    assert_eq!(f.bytes(LIVE), b"before");
    assert!(temporaries(&f).is_empty());
}

#[test]
fn drift_after_flush_blocks_the_rename_and_cleans_the_temporary() {
    let f = fixture();
    let store = store(&f, &Arc::default());
    f.file(LIVE, b"before");
    crash(&store, Some(b"before"), Some(b"after"));
    let result = store.write_antigravity_with(Some(b"after"), &Some(b"before".to_vec()), || {
        fs::write(f.0.join(LIVE), b"external").unwrap()
    });
    assert_eq!(result.err(), Some(TransactionError::Conflict));
    assert_eq!(f.bytes(LIVE), b"external");
    assert!(temporaries(&f).is_empty());
}

// Windows cannot rename a directory while the scope holds it open.
#[cfg(unix)]
#[test]
fn a_replaced_root_between_flush_and_rename_blocks_the_publish() {
    let f = fixture();
    let store = store(&f, &Arc::default());
    f.file(LIVE, b"before");
    crash(&store, Some(b"before"), Some(b"after"));
    let result = store.write_antigravity_with(Some(b"after"), &Some(b"before".to_vec()), || {
        fs::rename(f.0.join("antigravity"), f.0.join("old")).unwrap();
        fs::create_dir(f.0.join("antigravity")).unwrap();
    });
    assert!(result.is_err());
    assert!(temporaries(&f).is_empty());
    assert!(!f.0.join(LIVE).exists());
    assert_eq!(
        fs::read(f.0.join("old/mcp_config.json")).unwrap(),
        b"before"
    );
}

#[test]
fn links_non_files_and_hard_links_are_rejected_before_any_write() {
    let f = fixture();
    let store = store(&f, &Arc::default());
    fs::create_dir(f.0.join(LIVE)).unwrap();
    assert!(store.read(&TargetFile::AntigravityMcpConfig).is_err());
    assert!(store.apply(vec![change(None, Some(b"x"))]).is_err());
    fs::remove_dir(f.0.join(LIVE)).unwrap();
    let binding = roots(&f);
    f.file("other", b"synthetic");
    fs::hard_link(f.0.join("other"), f.0.join(LIVE)).unwrap();
    assert!(binding.read_config().is_err());
    assert!(store
        .apply(vec![change(Some(b"synthetic"), Some(b"x"))])
        .is_err());
    assert_eq!(f.bytes("other"), b"synthetic");
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        fs::remove_file(f.0.join(LIVE)).unwrap();
        symlink(f.0.join("other"), f.0.join(LIVE)).unwrap();
        assert!(binding.read_config().is_err());
        assert!(store
            .apply(vec![change(Some(b"synthetic"), Some(b"x"))])
            .is_err());
        assert_eq!(f.bytes("other"), b"synthetic");
    }
    assert!(!f.0.join("seiri/backups").exists());
}

#[test]
fn any_pending_record_blocks_every_scope() {
    let f = fixture();
    let vault = Arc::new(KeyVault::default());
    let agy = store(&f, &vault);
    f.file(LIVE, b"before");
    crash(&agy, Some(b"before"), Some(b"after"));
    let claude =
        FileTransactions::open_with_keys(&f.0.join("seiri"), &f.0.join("claude"), vault.clone())
            .unwrap();
    let codex = FileTransactions::open_codex_with_keys(
        &f.0.join("seiri"),
        &f.0.join("codex"),
        vault.clone(),
    )
    .unwrap();
    assert!(claude.has_antigravity_pending().unwrap());
    assert!(codex.has_pending().unwrap());
    for foreign in [&claude, &codex] {
        assert_eq!(
            foreign.recover().err(),
            Some(TransactionError::RecoveryRequired)
        );
    }
    assert_eq!(
        claude.apply(vec![claude_change()]).err(),
        Some(TransactionError::RecoveryRequired)
    );
    assert_eq!(
        agy.apply(vec![change(Some(b"before"), Some(b"again"))])
            .err(),
        Some(TransactionError::RecoveryRequired)
    );
    assert!(f.0.join(POINTER).exists());
    assert_eq!(f.bytes(LIVE), b"before");
}

fn claude_change() -> FileChange {
    FileChange {
        target: TargetFile::Command { name: "x".into() },
        expected: None,
        replacement: Some(b"x".to_vec()),
    }
}

#[test]
fn a_codex_pending_record_is_not_an_antigravity_record() {
    let f = fixture();
    let vault = Arc::new(KeyVault::default());
    let codex = FileTransactions::open_codex_with_keys(
        &f.0.join("seiri"),
        &f.0.join("codex"),
        vault.clone(),
    )
    .unwrap();
    f.file("codex/config.toml", b"before");
    assert!(catch_unwind(AssertUnwindSafe(|| {
        let _ = codex.apply_with(
            vec![FileChange {
                target: TargetFile::CodexMcpConfig,
                expected: Some(b"before".to_vec()),
                replacement: Some(b"after".to_vec()),
            }],
            |_| panic!("crash"),
        );
    }))
    .is_err());
    let agy = store(&f, &vault);
    assert!(!agy.has_antigravity_pending().unwrap());
    assert_eq!(
        agy.recover().err(),
        Some(TransactionError::RecoveryRequired)
    );
    assert_eq!(
        agy.apply(vec![change(None, Some(b"x"))]).err(),
        Some(TransactionError::RecoveryRequired)
    );
    assert!(!f.0.join(LIVE).exists());
}
