//! Recovery and lost-key release of Antigravity records. Synthetic roots only.
use super::antigravity::{crash, fixture, roots, store, LIVE, POINTER};
use super::*;

const MARKER: &str = "seiri/backup-key-in-use";
const TARGET: TargetFile = TargetFile::AntigravityMcpConfig;

type Pending4 = (Fixture, Arc<KeyVault>, FileTransactions, Pending);

/// A transaction interrupted before its first write; `before` is the live config.
fn pending_with(before: Option<&[u8]>, after: Option<&[u8]>) -> Pending4 {
    let f = fixture();
    let vault = Arc::new(KeyVault::default());
    let store = store(&f, &vault);
    if let Some(before) = before {
        f.file(LIVE, before);
    }
    let pending = crash(&store, before, after);
    (f, vault, store, pending)
}

/// Continues the interrupted transaction up to and including the rename.
fn publish_after(store: &FileTransactions, before: Option<&[u8]>, after: &[u8]) {
    store
        .write(&TARGET, Some(after), &before.map(<[u8]>::to_vec))
        .unwrap();
}

fn temporary(id: &str) -> String {
    format!("antigravity/.seiri-antigravity-{id}.tmp")
}

fn release_all(
    f: &Fixture,
    vault: &Arc<KeyVault>,
) -> Result<(), crate::activation_apply::ActivationError> {
    crate::activation_apply::release_mcp_coordinated_with_vault(
        &f.0.join("seiri"),
        &f.0.join("claude"),
        &f.0.join("codex"),
        &f.0.join("agents"),
        &f.0.join("antigravity"),
        &f.0.join("home"),
        true,
        vault.clone(),
    )
}

#[test]
fn recovery_rolls_back_to_the_recorded_before_bytes() {
    let (f, _, store, pending) = pending_with(Some(b"before"), Some(b"after"));
    assert!(matches!(store.recover().unwrap(), Recovery::RolledBack(_)));
    assert_eq!(f.bytes(LIVE), b"before");
    assert!(!f.0.join(POINTER).exists());
    assert!(f.record_path(&pending.id).join("rolled-back").exists());
    let pending = crash(&store, Some(b"before"), Some(b"after"));
    publish_after(&store, Some(b"before"), b"after");
    assert_eq!(f.bytes(LIVE), b"after");
    assert!(matches!(store.recover().unwrap(), Recovery::RolledBack(_)));
    assert_eq!(f.bytes(LIVE), b"before");
    assert!(!f.0.join(temporary(&pending.id)).exists());
    assert!(matches!(store.recover().unwrap(), Recovery::NothingPending));
}

#[test]
fn recovery_of_a_committed_record_only_clears_the_pointer() {
    let (f, _, store, pending) = pending_with(Some(b"before"), Some(b"after"));
    publish_after(&store, Some(b"before"), b"after");
    fs::write(f.record_path(&pending.id).join("completed"), b"1").unwrap();
    assert!(matches!(store.recover().unwrap(), Recovery::Completed(_)));
    assert_eq!(f.bytes(LIVE), b"after");
    assert!(!f.0.join(POINTER).exists());
}

#[test]
fn recovery_removes_only_the_exact_reserved_temporary() {
    let (f, _, store, pending) = pending_with(Some(b"before"), Some(b"after"));
    f.file(&temporary(&pending.id), b"leftover");
    f.file("antigravity/.seiri-antigravity-1-2-3.tmp", b"foreign");
    f.file("antigravity/notes.tmp", b"foreign");
    assert!(matches!(store.recover().unwrap(), Recovery::RolledBack(_)));
    assert!(!f.0.join(temporary(&pending.id)).exists());
    assert!(f
        .0
        .join("antigravity/.seiri-antigravity-1-2-3.tmp")
        .exists());
    assert!(f.0.join("antigravity/notes.tmp").exists());
    assert_eq!(f.bytes(LIVE), b"before");
}

#[test]
fn recovery_keeps_the_pointer_when_the_temporary_is_not_a_plain_file() {
    let (f, _, store, pending) = pending_with(Some(b"before"), Some(b"after"));
    let temp = f.0.join(temporary(&pending.id));
    fs::create_dir(&temp).unwrap();
    assert!(store.recover().is_err());
    assert!(temp.is_dir() && f.0.join(POINTER).exists());
    fs::remove_dir(&temp).unwrap();
    f.file("outside", b"synthetic");
    fs::hard_link(f.0.join("outside"), &temp).unwrap();
    assert!(store.recover().is_err());
    assert!(temp.exists() && f.0.join(POINTER).exists());
    assert_eq!(f.bytes("outside"), b"synthetic");
    #[cfg(unix)]
    {
        fs::remove_file(&temp).unwrap();
        std::os::unix::fs::symlink(f.0.join("outside"), &temp).unwrap();
        assert!(store.recover().is_err());
        assert!(temp.symlink_metadata().is_ok() && f.0.join(POINTER).exists());
        assert_eq!(f.bytes("outside"), b"synthetic");
    }
    assert_eq!(f.bytes(LIVE), b"before");
}

#[test]
fn recovery_refuses_unknown_drift_and_never_overwrites_it() {
    let (f, _, store, pending) = pending_with(Some(b"before"), Some(b"after"));
    f.file(LIVE, b"external edit");
    assert_eq!(
        store.recover().err(),
        Some(TransactionError::RecoveryRequired)
    );
    assert_eq!(f.bytes(LIVE), b"external edit");
    assert!(f.0.join(POINTER).exists());
    assert!(!f.record_path(&pending.id).join("rolled-back").exists());
}

#[test]
fn recovery_refuses_a_replaced_root_and_opens_no_unrelated_path() {
    let (f, vault, store, pending) = pending_with(Some(b"before"), Some(b"after"));
    f.file(&temporary(&pending.id), b"leftover");
    // An open directory handle blocks a rename on Windows.
    drop(store);
    fs::rename(f.0.join("antigravity"), f.0.join("old")).unwrap();
    fs::create_dir(f.0.join("antigravity")).unwrap();
    f.file(LIVE, b"replacement root");
    let store = FileTransactions::open_antigravity_with_keys(roots(&f), vault).unwrap();
    assert!(store.recover().is_err());
    assert!(f.0.join(POINTER).exists());
    assert_eq!(f.bytes(LIVE), b"replacement root");
    assert_eq!(f.bytes("old/mcp_config.json"), b"before");
    assert!(f
        .0
        .join("old")
        .join(format!(".seiri-antigravity-{}.tmp", pending.id))
        .exists());
}

#[test]
fn recovery_with_an_absent_before_side_fails_closed_without_unlinking() {
    let (f, _, store, _) = pending_with(None, Some(b"after"));
    // Interrupted before the rename: nothing was published, so nothing needs removal.
    assert!(matches!(store.recover().unwrap(), Recovery::RolledBack(_)));
    assert!(!f.0.join(LIVE).exists());
    let pending = crash(&store, None, Some(b"after"));
    publish_after(&store, None, b"after");
    for _ in 0..2 {
        assert_eq!(
            store.recover().err(),
            Some(TransactionError::RecoveryRequired)
        );
        assert_eq!(f.bytes(LIVE), b"after");
        assert!(f.0.join(POINTER).exists());
        assert!(!f.record_path(&pending.id).join("rolled-back").exists());
    }
}

#[test]
fn release_needs_an_acknowledgement_an_unreadable_key_and_its_own_scope() {
    let (f, vault, store, pending) = pending_with(Some(b"before"), Some(b"after"));
    assert_eq!(
        store.release_antigravity_pending(false).err(),
        Some(TransactionError::Invalid)
    );
    assert_eq!(
        store.release_antigravity_pending(true).err(),
        Some(TransactionError::Conflict),
        "a readable key is never released"
    );
    let claude =
        FileTransactions::open_with_keys(&f.0.join("seiri"), &f.0.join("claude"), vault.clone())
            .unwrap();
    assert_eq!(
        claude.release_antigravity_pending(true).err(),
        Some(TransactionError::Invalid)
    );
    assert!(f.0.join(POINTER).exists());
    assert!(!f.record_path(&pending.id).join(RELEASED).exists());
}

#[test]
fn release_never_opens_the_live_config_and_clears_the_pointer_last() {
    let (f, vault, store, pending) = pending_with(Some(b"before"), Some(b"after"));
    publish_after(&store, Some(b"before"), b"after");
    f.file(&temporary(&pending.id), b"leftover");
    // A hard-linked live config cannot be read; a release that opened it would fail.
    f.file("outside", b"synthetic");
    fs::remove_file(f.0.join(LIVE)).unwrap();
    fs::hard_link(f.0.join("outside"), f.0.join(LIVE)).unwrap();
    *vault.0.lock().unwrap() = None;
    assert!(store.pending_key_missing().unwrap());
    store.release_antigravity_pending(true).unwrap();
    assert_eq!(f.bytes(LIVE), b"synthetic");
    assert_eq!(f.bytes("outside"), b"synthetic");
    assert!(!f.0.join(temporary(&pending.id)).exists());
    assert!(f.record_path(&pending.id).join(RELEASED).exists());
    assert!(!f.0.join(POINTER).exists());
    assert!(
        f.0.join(MARKER).exists(),
        "the key marker is released later"
    );
    assert!(
        store.undo(&pending.id).is_err(),
        "a released record is never undone"
    );
    assert_eq!(f.bytes(LIVE), b"synthetic");
    store.release_antigravity_pending(true).unwrap();
}

#[test]
fn release_finishes_after_an_interruption_between_marker_and_pointer() {
    let (f, vault, store, pending) = pending_with(None, Some(b"after"));
    publish_after(&store, None, b"after");
    *vault.0.lock().unwrap() = None;
    fs::write(f.record_path(&pending.id).join(RELEASED), b"1").unwrap();
    assert!(f.0.join(POINTER).exists());
    store.release_antigravity_pending(true).unwrap();
    assert!(!f.0.join(POINTER).exists());
    assert_eq!(
        f.bytes(LIVE),
        b"after",
        "an absent before side is never unlinked"
    );
}

#[test]
fn release_keeps_pointer_and_marker_when_cleanup_or_scope_is_unsafe() {
    let (f, vault, store, pending) = pending_with(Some(b"before"), Some(b"after"));
    *vault.0.lock().unwrap() = None;
    let temp = f.0.join(temporary(&pending.id));
    f.file("outside", b"synthetic");
    fs::hard_link(f.0.join("outside"), &temp).unwrap();
    assert!(store.release_antigravity_pending(true).is_err());
    assert!(release_all(&f, &vault).is_err());
    for _ in 0..2 {
        assert!(f.0.join(POINTER).exists() && f.0.join(MARKER).exists());
        assert!(!f.record_path(&pending.id).join(RELEASED).exists());
    }
    assert!(temp.exists());
    fs::remove_file(&temp).unwrap();
    f.file("seiri/antigravity-activation-state.json", b"reserved");
    assert!(store.release_antigravity_pending(true).is_err());
    assert!(release_all(&f, &vault).is_err());
    assert!(f.0.join(POINTER).exists() && f.0.join(MARKER).exists());
    fs::remove_file(f.0.join("seiri/antigravity-activation-state.json")).unwrap();
    // An open directory handle blocks a rename on Windows.
    drop(store);
    fs::rename(f.0.join("antigravity"), f.0.join("old")).unwrap();
    assert!(release_all(&f, &vault).is_err());
    fs::create_dir(f.0.join("antigravity")).unwrap();
    f.file(LIVE, b"unrelated");
    assert!(release_all(&f, &vault).is_err());
    assert!(
        FileTransactions::open_antigravity_with_keys(roots(&f), vault.clone())
            .unwrap()
            .release_antigravity_pending(true)
            .is_err()
    );
    assert!(f.0.join(POINTER).exists() && f.0.join(MARKER).exists());
    assert_eq!(f.bytes(LIVE), b"unrelated");
    assert_eq!(f.bytes("old/mcp_config.json"), b"before");
}

#[test]
fn coordinated_release_handles_antigravity_before_the_marker_and_is_repeatable() {
    let (f, vault, store, pending) = pending_with(Some(b"before"), Some(b"after"));
    publish_after(&store, Some(b"before"), b"after");
    f.file(&temporary(&pending.id), b"leftover");
    *vault.0.lock().unwrap() = None;
    release_all(&f, &vault).unwrap();
    assert!(!f.0.join(POINTER).exists());
    assert!(!f.0.join(MARKER).exists());
    assert!(f.record_path(&pending.id).join(RELEASED).exists());
    assert_eq!(f.bytes(LIVE), b"after");
    assert!(!f.0.join(temporary(&pending.id)).exists());
    release_all(&f, &vault).unwrap();
    assert!(!f.0.join(MARKER).exists());
}

#[test]
fn legacy_release_entry_points_fail_closed_for_an_antigravity_record() {
    let (f, vault, store, pending) = pending_with(Some(b"before"), Some(b"after"));
    publish_after(&store, Some(b"before"), b"after");
    *vault.0.lock().unwrap() = None;
    let claude =
        FileTransactions::open_with_keys(&f.0.join("seiri"), &f.0.join("claude"), vault.clone())
            .unwrap();
    assert_eq!(
        store.recover_without_mcp().err(),
        Some(TransactionError::Invalid)
    );
    assert_eq!(
        claude.recover_without_mcp().err(),
        Some(TransactionError::RecoveryRequired)
    );
    assert_eq!(
        claude.release_mcp_marker().err(),
        Some(TransactionError::RecoveryRequired)
    );
    assert!(crate::activation_apply::release_mcp_with_vault(
        &f.0.join("seiri"),
        &f.0.join("claude"),
        true,
        vault.clone()
    )
    .is_err());
    assert!(f.0.join(POINTER).exists() && f.0.join(MARKER).exists());
    assert_eq!(f.bytes(LIVE), b"after");
    assert!(!f.record_path(&pending.id).join(RELEASED).exists());
    f.file("seiri/antigravity-activation-state.json", b"reserved");
    f.file("seiri/backup-key-in-use", b"1");
    assert!(claude.release_mcp_marker().is_err());
    assert!(f.0.join(MARKER).exists());
}

#[test]
fn profile_plaintext_recovery_and_lost_key_release_skip_the_live_config() {
    for lost_key in [false, true] {
        let f = fixture();
        let vault = Arc::new(KeyVault::default());
        let store = store(&f, &vault);
        f.file(LIVE, b"before");
        f.file("antigravity/AGENTS.md", b"original");
        let changes = vec![
            FileChange {
                target: TargetFile::AntigravityInstructions,
                expected: Some(b"original".to_vec()),
                replacement: Some(b"managed".to_vec()),
            },
            FileChange {
                target: TARGET,
                expected: Some(b"before".to_vec()),
                replacement: Some(b"after".to_vec()),
            },
        ];
        assert!(catch_unwind(AssertUnwindSafe(|| {
            let _ = store.apply_antigravity_named_with(
                unique_id(),
                changes,
                &BTreeSet::new(),
                |_, _| Ok(()),
                |index| {
                    if index == 1 {
                        panic!("crash");
                    }
                    Ok(())
                },
            );
        }))
        .is_err());
        assert_eq!(f.bytes("antigravity/AGENTS.md"), b"managed");
        if lost_key {
            *vault.0.lock().unwrap() = None;
            fs::remove_file(f.0.join(LIVE)).unwrap();
            fs::create_dir(f.0.join(LIVE)).unwrap();
            release_all(&f, &vault).unwrap();
            release_all(&f, &vault).unwrap();
            assert!(f.0.join(LIVE).is_dir());
            assert!(!f.0.join(MARKER).exists());
        } else {
            store.recover().unwrap();
            assert_eq!(f.bytes(LIVE), b"before");
        }
        assert_eq!(f.bytes("antigravity/AGENTS.md"), b"original");
        assert!(!f.0.join(POINTER).exists());
    }
}

fn skill_change(name: &str, bytes: &[u8]) -> FileChange {
    FileChange {
        target: TargetFile::AntigravitySkill {
            name: name.into(),
            components: vec!["SKILL.md".into()],
        },
        expected: None,
        replacement: Some(bytes.to_vec()),
    }
}

#[test]
fn antigravity_skill_is_published_bound_and_recorded() {
    let f = fixture();
    let vault = Arc::new(KeyVault::default());
    let store = store(&f, &vault);
    let mut recorded = None;
    store
        .apply_antigravity_named(
            unique_id(),
            vec![skill_change("sample", b"skill")],
            &BTreeSet::from(["sample".into()]),
            |bindings, _| {
                recorded = Some(bindings.clone());
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(f.bytes("antigravity/skills/sample/SKILL.md"), b"skill");
    let recorded = recorded.unwrap();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded, store.antigravity_skill_identities().unwrap());
    let reopened = super::antigravity::store(&f, &vault);
    reopened.bind_antigravity_skills(&recorded).unwrap();
    let mut wrong = recorded.clone();
    wrong.get_mut("sample").unwrap().1 += 1;
    assert_eq!(
        super::antigravity::store(&f, &vault)
            .bind_antigravity_skills(&wrong)
            .err(),
        Some(TransactionError::Conflict)
    );
    assert!(!f.0.join(POINTER).exists());
}

#[test]
fn antigravity_skill_name_that_exists_is_never_adopted() {
    for populated in [true, false] {
        let f = fixture();
        let vault = Arc::new(KeyVault::default());
        let store = store(&f, &vault);
        fs::create_dir_all(f.0.join("antigravity/skills/sample")).unwrap();
        if populated {
            f.file("antigravity/skills/sample/SKILL.md", b"foreign");
        }
        let result = store.apply_antigravity_named(
            unique_id(),
            vec![skill_change("sample", b"skill")],
            &BTreeSet::from(["sample".into()]),
            |_, _| panic!("must not finalize"),
        );
        assert_eq!(result.err(), Some(TransactionError::Conflict));
        assert!(!f.0.join("antigravity/skills/sample/SKILL.md").exists() || populated);
        assert!(!f.0.join(POINTER).exists());
        assert!(fs::read_dir(f.0.join("antigravity/skills"))
            .unwrap()
            .all(|entry| !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".seiri-antigravity-")));
    }
}

#[test]
fn antigravity_skill_limit_is_enforced_before_any_write() {
    let f = fixture();
    let vault = Arc::new(KeyVault::default());
    let store = store(&f, &vault);
    let names: BTreeSet<String> = (0..513).map(|index| format!("skill-{index}")).collect();
    let result = store.apply_antigravity_named(
        unique_id(),
        vec![skill_change("skill-0", b"skill")],
        &names,
        |_, _| panic!("must not finalize"),
    );
    assert_eq!(result.err(), Some(TransactionError::Limit));
    assert!(!f.0.join("antigravity/skills").exists());
    assert!(!f.0.join(POINTER).exists());
}

#[test]
fn antigravity_skill_failure_before_the_record_removes_the_new_directory() {
    let f = fixture();
    let vault = Arc::new(KeyVault::default());
    let store = store(&f, &vault);
    let result = store.apply_antigravity_named(
        unique_id(),
        vec![skill_change("sample", b"skill")],
        &BTreeSet::from(["sample".into()]),
        |_, _| Err(TransactionError::Invalid),
    );
    assert_eq!(result.err(), Some(TransactionError::Invalid));
    assert!(!f.0.join("antigravity/skills/sample").exists());
    assert!(store.antigravity_skill_identities().unwrap().is_empty());
    assert!(!f.0.join(POINTER).exists());
}

#[test]
fn recovery_of_an_interrupted_skill_creation_leaves_no_half_skill() {
    let f = fixture();
    let vault = Arc::new(KeyVault::default());
    let store = store(&f, &vault);
    assert!(catch_unwind(AssertUnwindSafe(|| {
        let _ = store.apply_antigravity_named_with(
            unique_id(),
            vec![skill_change("sample", b"skill")],
            &BTreeSet::from(["sample".into()]),
            |_, _| Ok(()),
            |_| panic!("crash"),
        );
    }))
    .is_err());
    let pending = store.pending().unwrap().unwrap();
    // A crash right after the rename can also leave the reserved name behind.
    let temp = f.0.join(format!(
        "antigravity/skills/.seiri-antigravity-{}.tmp",
        pending.id
    ));
    fs::create_dir(&temp).unwrap();
    drop(store);
    let reopened = super::antigravity::store(&f, &vault);
    assert!(matches!(
        reopened.recover().unwrap(),
        Recovery::RolledBack(_)
    ));
    assert!(!temp.exists());
    assert!(!f.0.join("antigravity/skills/sample/SKILL.md").exists());
    assert!(!f.0.join(POINTER).exists());
    assert!(matches!(
        reopened.recover().unwrap(),
        Recovery::NothingPending
    ));
}

#[test]
fn blocked_profile_can_check_and_recover_a_pending_transaction() {
    use crate::activation_apply::{
        antigravity_status_with_vault, prepare_antigravity_with_vault,
        recover_antigravity_with_vault, SkillMode,
    };
    use crate::profile_store::ProfileStore;
    let (f, vault, store, _) = pending_with(Some(b"before"), Some(b"after"));
    drop(store);
    f.file(
        "seiri/profiles/blocked.toml",
        b"name='blocked'\nscope='global'\ntargets=['antigravity']\nskills=['sample']\n",
    );
    let profiles = ProfileStore::new(f.0.join("seiri"));
    let blocked = prepare_antigravity_with_vault(
        &profiles,
        roots(&f),
        "blocked",
        SkillMode::Copy,
        vault.clone(),
    );
    assert!(blocked.plan.is_none());
    let status = antigravity_status_with_vault(roots(&f), vault.clone()).unwrap();
    assert!(status.recovery_required);
    assert!(status.undo_transaction.is_none());
    assert!(f.0.join(POINTER).exists());
    assert!(recover_antigravity_with_vault(roots(&f), false, vault.clone()).is_err());
    assert!(f.0.join(POINTER).exists());
    recover_antigravity_with_vault(roots(&f), true, vault).unwrap();
    assert!(!f.0.join(POINTER).exists());
    assert_eq!(f.bytes(LIVE), b"before");
}

#[test]
fn status_does_not_offer_antigravity_recovery_for_other_scopes() {
    use crate::activation_apply::antigravity_status_with_vault;
    let (f, vault, store, _) = pending_with(Some(b"before"), Some(b"after"));
    drop(store);
    let path = f.0.join(POINTER);
    let original: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for (agent, project) in [
        (Some("codex"), None),
        (None, None),
        (None, Some("0123456789abcdef0123456789abcdef")),
    ] {
        let mut pointer = original.clone();
        let object = pointer.as_object_mut().unwrap();
        if let Some(agent) = agent {
            object.insert("agent".into(), agent.into());
        } else {
            object.remove("agent");
        }
        if let Some(project) = project {
            object.insert("project".into(), project.into());
        } else {
            object.remove("project");
            if agent.is_none() {
                object.remove("identity");
            }
        }
        fs::write(&path, serde_json::to_vec(&pointer).unwrap()).unwrap();
        let status = antigravity_status_with_vault(roots(&f), vault.clone()).unwrap();
        assert!(status.other_recovery_required);
        assert!(
            !status.recovery_required && !status.mcp_release && status.undo_transaction.is_none()
        );
        assert!(path.exists());
    }
}
