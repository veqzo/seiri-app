//! Group journal, apply, recovery and pointer compatibility (ADR 0037). Synthetic roots only.
use super::antigravity::{fixture, store as antigravity_store};
use super::*;
use crate::file_transactions::group::{apply_group_with, GroupStep};

const CLAUDE: &str = "claude/commands/a.md";
const CODEX: &str = "codex/AGENTS.md";
const ANTI: &str = "antigravity/AGENTS.md";
const CODEX_CONFIG: &str = "codex/config.toml";
const ANTI_CONFIG: &str = "antigravity/mcp_config.json";
const POINTER: &str = "seiri/activation-pending.json";
const ID: &str = "1-2-3";

fn claude(f: &Fixture, vault: &Arc<KeyVault>) -> FileTransactions {
    FileTransactions::open_with_keys(&f.0.join("seiri"), &f.0.join("claude"), vault.clone())
        .unwrap()
}
fn codex(f: &Fixture, vault: &Arc<KeyVault>) -> FileTransactions {
    codex_with(f, vault, "agents", "home")
}
/// A Codex scope captured with its own shared agents and home folders.
fn codex_with(f: &Fixture, vault: &Arc<KeyVault>, agents: &str, home: &str) -> FileTransactions {
    fs::create_dir_all(f.0.join(agents)).unwrap();
    fs::create_dir_all(f.0.join(home)).unwrap();
    let roots = CodexProfileRoots::capture(
        &f.0.join("seiri"),
        &f.0.join("codex"),
        &f.0.join(agents),
        &f.0.join("claude"),
        &f.0.join(home),
    )
    .unwrap();
    FileTransactions::open_codex_profile_with_keys(roots, vault.clone()).unwrap()
}
fn change(target: TargetFile, before: Option<&[u8]>, after: Option<&[u8]>) -> FileChange {
    FileChange {
        target,
        expected: before.map(<[u8]>::to_vec),
        replacement: after.map(<[u8]>::to_vec),
    }
}
/// Claude, Codex and (with `all`) Antigravity members; the Antigravity changes create
/// its instructions and replace its pre-created config.
fn members(f: &Fixture, vault: &Arc<KeyVault>, all: bool) -> Vec<GroupMember> {
    let command = TargetFile::Command { name: "a".into() };
    let mut members = vec![
        GroupMember::new(
            claude(f, vault),
            vec![change(command, None, Some(b"claude-new"))],
        ),
        GroupMember::new(
            codex(f, vault),
            vec![
                change(TargetFile::CodexInstructions, None, Some(b"codex-new")),
                change(
                    TargetFile::CodexMcpConfig,
                    Some(b"old = 1"),
                    Some(b"new = 2"),
                ),
            ],
        ),
    ];
    if all {
        members.push(GroupMember::new(
            antigravity_store(f, vault),
            vec![
                change(TargetFile::AntigravityInstructions, None, Some(b"anti-new")),
                change(
                    TargetFile::AntigravityMcpConfig,
                    Some(b"{}"),
                    Some(b"{\"a\":1}"),
                ),
            ],
        ));
    }
    members
}
fn setup() -> (Fixture, Arc<KeyVault>) {
    let f = fixture();
    f.file(CODEX_CONFIG, b"old = 1");
    f.file(ANTI_CONFIG, b"{}");
    (f, Arc::default())
}
fn recover(f: &Fixture, vault: &Arc<KeyVault>, all: bool) -> Result<Recovery, TransactionError> {
    let mut stores = vec![claude(f, vault), codex(f, vault)];
    if all {
        stores.push(antigravity_store(f, vault));
    }
    recover_group(stores)
}
fn exists(f: &Fixture, path: &str) -> bool {
    f.0.join(path).exists()
}
fn group_dir(f: &Fixture) -> PathBuf {
    f.0.join("seiri/backups").join(ID).join("group")
}
/// Stops the apply after `stop`, as a crash would; nothing is rolled back.
fn crash_after(f: &Fixture, vault: &Arc<KeyVault>, stop: GroupStep) {
    let result = apply_group_with(ID.into(), members(f, vault, true), |step| {
        if step == stop {
            Err(TransactionError::Unavailable)
        } else {
            Ok(())
        }
    });
    assert_eq!(result.err(), Some(TransactionError::Unavailable));
}

#[test]
fn two_and_three_agent_groups_apply_and_complete_durably() {
    for all in [false, true] {
        let (f, vault) = setup();
        let record = apply_group(ID.into(), members(&f, &vault, all)).unwrap();
        assert_eq!(record.files, if all { 5 } else { 3 });
        assert_eq!(f.bytes(CLAUDE), b"claude-new");
        assert_eq!(f.bytes(CODEX), b"codex-new");
        assert_eq!(f.bytes(CODEX_CONFIG), b"new = 2");
        assert_eq!(exists(&f, ANTI), all);
        assert!(!exists(&f, POINTER));
        assert!(group_dir(&f).join("completed").exists());
        assert!(!group_dir(&f).join("rolled-back").exists());
        // Single-scope readers cannot load the record, and its sealed sides leak nothing.
        assert!(claude(&f, &vault).archive(ID, false).is_err());
        let sealed = fs::read(group_dir(&f).join("codex/before/1.bin")).unwrap();
        assert_eq!(sealed.len(), b"old = 1".len() + OVERHEAD);
        assert!(!String::from_utf8_lossy(&sealed).contains("old = 1"));
        assert!(matches!(
            recover(&f, &vault, all).unwrap(),
            Recovery::NothingPending
        ));
    }
}

#[test]
fn a_crash_after_every_publication_step_recovers_to_the_right_side() {
    let steps = [
        GroupStep::Archive,
        GroupStep::Pointer,
        GroupStep::Mutation(0),
        GroupStep::Mutation(1),
        GroupStep::Mutation(2),
        GroupStep::Mutation(3),
        GroupStep::Mutation(4),
        GroupStep::Completed,
    ];
    for stop in steps {
        let (f, vault) = setup();
        crash_after(&f, &vault, stop);
        assert_eq!(exists(&f, POINTER), stop != GroupStep::Archive, "{stop:?}");
        let recovered = recover(&f, &vault, true).unwrap();
        assert!(!exists(&f, POINTER), "{stop:?}");
        if stop == GroupStep::Completed {
            assert!(matches!(recovered, Recovery::Completed(_)));
            assert_eq!(f.bytes(CLAUDE), b"claude-new");
            assert_eq!(f.bytes(ANTI_CONFIG), b"{\"a\":1}");
            continue;
        }
        assert!(
            matches!(
                (&recovered, stop),
                (Recovery::NothingPending, GroupStep::Archive)
                    | (Recovery::RolledBack(_), GroupStep::Pointer)
                    | (Recovery::RolledBack(_), GroupStep::Mutation(_))
            ),
            "{stop:?}"
        );
        assert!(!exists(&f, CLAUDE), "{stop:?}");
        assert!(!exists(&f, CODEX), "{stop:?}");
        assert!(!exists(&f, ANTI), "{stop:?}");
        assert_eq!(f.bytes(CODEX_CONFIG), b"old = 1");
        assert_eq!(f.bytes(ANTI_CONFIG), b"{}");
        if stop != GroupStep::Archive {
            assert!(group_dir(&f).join("rolled-back").exists());
        }
        // Repeatable: a second recovery finds nothing.
        assert!(matches!(
            recover(&f, &vault, true).unwrap(),
            Recovery::NothingPending
        ));
    }
}

#[test]
fn rollback_restores_in_reverse_mutation_order() {
    let (f, vault) = setup();
    fs::remove_file(f.0.join(ANTI_CONFIG)).unwrap();
    let mut members = members(&f, &vault, false);
    members.push(GroupMember::new(
        antigravity_store(&f, &vault),
        vec![change(
            TargetFile::AntigravityMcpConfig,
            None,
            Some(b"{\"a\":1}"),
        )],
    ));
    let result = apply_group_with(ID.into(), members, |step| {
        if step == GroupStep::Mutation(3) {
            Err(TransactionError::Unavailable)
        } else {
            Ok(())
        }
    });
    assert!(result.is_err());
    // Removing a created Antigravity config fails closed. It is restored first in
    // reverse order, so Claude and Codex still hold their new bytes.
    assert_eq!(
        recover(&f, &vault, true).err(),
        Some(TransactionError::RecoveryRequired)
    );
    assert!(exists(&f, POINTER));
    assert_eq!(f.bytes(CLAUDE), b"claude-new");
    assert_eq!(f.bytes(CODEX), b"codex-new");
    assert_eq!(f.bytes(CODEX_CONFIG), b"new = 2");
}

#[test]
fn drift_during_recovery_keeps_the_pointer_and_overwrites_nothing() {
    let (f, vault) = setup();
    crash_after(&f, &vault, GroupStep::Mutation(4));
    f.file(CODEX, b"foreign edit");
    assert_eq!(
        recover(&f, &vault, true).err(),
        Some(TransactionError::RecoveryRequired)
    );
    assert!(exists(&f, POINTER));
    assert_eq!(f.bytes(CLAUDE), b"claude-new");
    assert_eq!(f.bytes(CODEX), b"foreign edit");
    assert_eq!(f.bytes(CODEX_CONFIG), b"new = 2");
    assert_eq!(f.bytes(ANTI_CONFIG), b"{\"a\":1}");
    assert!(!group_dir(&f).join("rolled-back").exists());
}

#[test]
fn a_failed_mutation_rolls_the_whole_group_back() {
    let (f, vault) = setup();
    let mut members = members(&f, &vault, true);
    members.swap(0, 2);
    // The Codex config drifts after planning: its guarded write fails after Claude's.
    f.file(CODEX_CONFIG, b"changed after the plan");
    assert_eq!(
        apply_group(ID.into(), members).err(),
        Some(TransactionError::Conflict)
    );
    assert!(!exists(&f, POINTER));
    assert!(!exists(&f, CLAUDE));
    assert!(!exists(&f, ANTI));
    assert_eq!(f.bytes(CODEX_CONFIG), b"changed after the plan");
}

#[test]
fn a_pending_single_scope_record_refuses_a_new_group() {
    let (f, vault) = setup();
    let store = claude(&f, &vault);
    f.file("claude/commands/b.md", b"one");
    assert!(catch_unwind(AssertUnwindSafe(|| {
        let _ = store.apply_with(vec![f.change("b", Some(b"one"), Some(b"two"))], |_| {
            panic!("crash")
        });
    }))
    .is_err());
    assert_eq!(
        apply_group(ID.into(), members(&f, &vault, true)).err(),
        Some(TransactionError::RecoveryRequired)
    );
    assert!(!exists(&f, CLAUDE));
    assert!(!f.0.join("seiri/backups").join(ID).exists());
}

#[test]
fn single_scope_readers_reject_the_real_group_pointer() {
    let (f, vault) = setup();
    crash_after(&f, &vault, GroupStep::Mutation(1));
    let pointer = f.bytes(POINTER);
    assert!(String::from_utf8_lossy(&pointer).contains("groupVersion"));
    let (claude, codex, anti) = (
        claude(&f, &vault),
        codex(&f, &vault),
        antigravity_store(&f, &vault),
    );
    for store in [&claude, &codex, &anti] {
        assert!(store.pending().is_err());
        assert!(store.has_pending().is_err());
        assert!(store.recover().is_err());
        assert_eq!(
            store.apply(vec![f.change("c", None, Some(b"x"))]).err(),
            Some(TransactionError::RecoveryRequired)
        );
    }
    assert!(codex.release_codex_pending(true).is_err());
    assert!(anti.release_antigravity_pending(true).is_err());
    assert!(claude.archive(ID, false).is_err());
    assert_eq!(f.bytes(POINTER), pointer);
    // Only the group coordinator resolves it.
    assert!(matches!(
        recover(&f, &vault, true).unwrap(),
        Recovery::RolledBack(_)
    ));
}

#[test]
fn group_input_is_validated_before_any_write() {
    let (f, vault) = setup();
    let single = members(&f, &vault, false).into_iter().take(1).collect();
    assert_eq!(
        apply_group(ID.into(), single).err(),
        Some(TransactionError::Invalid)
    );
    let mut with_link = members(&f, &vault, false);
    with_link[1].changes.push(change(
        TargetFile::CodexSkillLink { name: "s".into() },
        None,
        Some(b"1-2-3"),
    ));
    assert_eq!(
        apply_group(ID.into(), with_link).err(),
        Some(TransactionError::Invalid)
    );
    assert_eq!(
        apply_group("bad".into(), members(&f, &vault, false)).err(),
        Some(TransactionError::Invalid)
    );
    let duplicate = vec![
        GroupMember::new(claude(&f, &vault), vec![]),
        GroupMember::new(claude(&f, &vault), vec![]),
    ];
    assert_eq!(
        apply_group(ID.into(), duplicate).err(),
        Some(TransactionError::Invalid)
    );
    assert!(!exists(&f, CLAUDE));
    assert!(!exists(&f, POINTER));
    assert!(!f.0.join("seiri/backups").exists());
}

const TRACKED: [&str; 5] = [CLAUDE, CODEX, ANTI, CODEX_CONFIG, ANTI_CONFIG];
fn state(f: &Fixture) -> Vec<Option<Vec<u8>>> {
    TRACKED
        .iter()
        .map(|path| fs::read(f.0.join(path)).ok())
        .collect()
}
fn open_claude_at(f: &Fixture, vault: &Arc<KeyVault>, dir: &str) -> FileTransactions {
    FileTransactions::open_with_keys(&f.0.join("seiri"), &f.0.join(dir), vault.clone()).unwrap()
}
fn with_store(
    mut members: Vec<GroupMember>,
    index: usize,
    store: FileTransactions,
) -> Vec<GroupMember> {
    members[index].store = store;
    members
}

#[test]
fn inconsistent_participant_roots_block_apply_without_a_write() {
    let (f, vault) = setup();
    fs::create_dir_all(f.0.join("antigravity/nested")).unwrap();
    let all = || members(&f, &vault, true);
    let cases = vec![
        // The Claude root equals the Antigravity config home, or sits inside it.
        with_store(all(), 0, open_claude_at(&f, &vault, "antigravity")),
        with_store(all(), 0, open_claude_at(&f, &vault, "antigravity/nested")),
        // The shared agents or home folder differs between the captures.
        with_store(all(), 1, codex_with(&f, &vault, "agents2", "home")),
        with_store(all(), 1, codex_with(&f, &vault, "agents", "home2")),
    ];
    let before = state(&f);
    for members in cases {
        assert_eq!(
            apply_group(ID.into(), members).err(),
            Some(TransactionError::Invalid)
        );
        assert_eq!(state(&f), before);
        assert!(!exists(&f, POINTER));
        assert!(!f.0.join("seiri/backups").join(ID).exists());
    }
}

#[test]
fn inconsistent_participant_roots_block_recovery_without_a_write() {
    let (f, vault) = setup();
    fs::create_dir_all(f.0.join("antigravity/nested")).unwrap();
    crash_after(&f, &vault, GroupStep::Mutation(1));
    let before = state(&f);
    let pointer = f.bytes(POINTER);
    let cases = vec![
        vec![
            open_claude_at(&f, &vault, "antigravity/nested"),
            codex(&f, &vault),
            antigravity_store(&f, &vault),
        ],
        vec![
            open_claude_at(&f, &vault, "antigravity"),
            codex(&f, &vault),
            antigravity_store(&f, &vault),
        ],
        vec![
            claude(&f, &vault),
            codex_with(&f, &vault, "agents2", "home"),
            antigravity_store(&f, &vault),
        ],
        vec![
            claude(&f, &vault),
            codex_with(&f, &vault, "agents", "home2"),
            antigravity_store(&f, &vault),
        ],
    ];
    for stores in cases {
        assert_eq!(
            recover_group(stores).err(),
            Some(TransactionError::RecoveryRequired)
        );
        assert_eq!(state(&f), before);
        assert_eq!(f.bytes(POINTER), pointer);
        assert!(!group_dir(&f).join("rolled-back").exists());
    }
    // The consistent scopes still recover it.
    assert!(matches!(
        recover(&f, &vault, true).unwrap(),
        Recovery::RolledBack(_)
    ));
}

#[test]
fn members_with_different_vaults_fail_closed() {
    let (f, vault) = setup();
    let other: Arc<KeyVault> = Arc::default();
    let before = state(&f);
    assert_eq!(
        apply_group(
            ID.into(),
            with_store(members(&f, &vault, true), 1, codex(&f, &other))
        )
        .err(),
        Some(TransactionError::Invalid)
    );
    assert_eq!(state(&f), before);
    assert!(!exists(&f, POINTER));
    crash_after(&f, &vault, GroupStep::Mutation(1));
    let stores = vec![
        claude(&f, &vault),
        codex(&f, &other),
        antigravity_store(&f, &vault),
    ];
    assert_eq!(recover_group(stores).err(), Some(TransactionError::Invalid));
    assert!(exists(&f, POINTER));
}

/// Rewrites the published manifest, then expects a refused recovery that keeps the
/// pointer and every target.
fn tampered_recovery_is_refused(edit: impl FnOnce(&mut serde_json::Value)) {
    let (f, vault) = setup();
    crash_after(&f, &vault, GroupStep::Mutation(1));
    let path = group_dir(&f).join("manifest.json");
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    edit(&mut manifest);
    fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    let before = state(&f);
    let pointer = f.bytes(POINTER);
    assert_eq!(
        recover(&f, &vault, true).err(),
        Some(TransactionError::RecoveryRequired)
    );
    assert_eq!(state(&f), before);
    assert_eq!(f.bytes(POINTER), pointer);
    assert!(!group_dir(&f).join("rolled-back").exists());
}

#[test]
fn a_manifest_that_does_not_match_the_pointer_or_scopes_is_refused() {
    tampered_recovery_is_refused(|m| m["groupVersion"] = 11.into());
    tampered_recovery_is_refused(|m| m["id"] = "9-9-9".into());
    tampered_recovery_is_refused(|m| {
        let id = m["seiri"][0].as_u64().unwrap();
        m["seiri"][0] = (id + 1).into();
    });
    tampered_recovery_is_refused(|m| m["roots"]["capture"]["home"][0] = 1.into());
}

#[test]
fn both_completion_markers_are_refused() {
    let (f, vault) = setup();
    crash_after(&f, &vault, GroupStep::Mutation(1));
    fs::write(group_dir(&f).join("completed"), b"1").unwrap();
    fs::write(group_dir(&f).join("rolled-back"), b"1").unwrap();
    let before = state(&f);
    assert_eq!(
        recover(&f, &vault, true).err(),
        Some(TransactionError::RecoveryRequired)
    );
    assert_eq!(state(&f), before);
    assert!(exists(&f, POINTER));
}

fn reverse(sources: Vec<UndoSource>) -> Result<Vec<Vec<FileChange>>, TransactionError> {
    Ok(sources
        .into_iter()
        .map(|source| {
            source
                .changes
                .into_iter()
                .map(|mut change| FileChange {
                    target: change.target.clone(),
                    expected: change.replacement.take(),
                    replacement: change.expected.take(),
                })
                .collect()
        })
        .collect())
}
fn undo(f: &Fixture, vault: &Arc<KeyVault>) -> Result<TransactionRecord, TransactionError> {
    let stores = vec![
        claude(f, vault),
        codex(f, vault),
        antigravity_store(f, vault),
    ];
    undo_group(ID, stores, "9-9-9".into(), reverse)
}
fn release(f: &Fixture, vault: &Arc<KeyVault>) -> Result<(), TransactionError> {
    release_group_pending(vec![
        claude(f, vault),
        codex(f, vault),
        antigravity_store(f, vault),
    ])
}
fn lose_key(vault: &Arc<KeyVault>) {
    *vault.0.lock().unwrap() = None;
}

#[test]
fn group_undo_restores_every_participant_as_a_new_group_record() {
    let (f, vault) = setup();
    apply_group(ID.into(), members(&f, &vault, true)).unwrap();
    let record = undo(&f, &vault).unwrap();
    assert_eq!(record.id, "9-9-9");
    assert!(!exists(&f, CLAUDE));
    assert!(!exists(&f, CODEX));
    assert!(!exists(&f, ANTI));
    assert_eq!(f.bytes(CODEX_CONFIG), b"old = 1");
    assert_eq!(f.bytes(ANTI_CONFIG), b"{}");
    assert!(!exists(&f, POINTER));
    let new_group = f.0.join("seiri/backups/9-9-9/group");
    assert!(new_group.join("completed").exists());
    // The undone record stays in place and is not changed.
    assert!(group_dir(&f).join("completed").exists());
}

#[test]
fn group_undo_with_drift_in_any_participant_changes_nothing() {
    for path in [CLAUDE, CODEX, CODEX_CONFIG, ANTI_CONFIG] {
        let (f, vault) = setup();
        apply_group(ID.into(), members(&f, &vault, true)).unwrap();
        f.file(path, b"edited");
        let before = state(&f);
        assert_eq!(
            undo(&f, &vault).err(),
            Some(TransactionError::Conflict),
            "{path}"
        );
        assert_eq!(state(&f), before, "{path}");
        assert!(!exists(&f, POINTER), "{path}");
        assert!(!f.0.join("seiri/backups/9-9-9").exists(), "{path}");
    }
}

#[test]
fn group_undo_refuses_pending_unfinished_and_unknown_records() {
    let (f, vault) = setup();
    crash_after(&f, &vault, GroupStep::Mutation(1));
    assert_eq!(
        undo(&f, &vault).err(),
        Some(TransactionError::RecoveryRequired)
    );
    recover(&f, &vault, true).unwrap();
    // Rolled back: not undoable.
    assert_eq!(undo(&f, &vault).err(), Some(TransactionError::Conflict));
    let stores = vec![
        claude(&f, &vault),
        codex(&f, &vault),
        antigravity_store(&f, &vault),
    ];
    assert!(undo_group("no-such", stores, "9-9-9".into(), reverse).is_err());
}

#[test]
fn a_lost_key_release_rolls_back_only_plaintext_entries_of_an_incomplete_group() {
    let (f, vault) = setup();
    crash_after(&f, &vault, GroupStep::Mutation(4));
    let config = f.bytes(CODEX_CONFIG);
    lose_key(&vault);
    // Not a lost key: the release refuses.
    let other = Arc::new(KeyVault::default());
    *other.0.lock().unwrap() = Some([9; 32]);
    assert_eq!(release(&f, &other).err(), Some(TransactionError::Conflict));
    assert!(exists(&f, POINTER));
    release(&f, &vault).unwrap();
    assert!(!exists(&f, POINTER));
    assert!(!exists(&f, CLAUDE));
    assert!(!exists(&f, CODEX));
    assert!(!exists(&f, ANTI));
    // Encrypted entries are never read or changed.
    assert_eq!(f.bytes(CODEX_CONFIG), config);
    assert!(group_dir(&f).join("mcp-released").exists());
    assert!(group_dir(&f).join("rolled-back").exists());
    // Idempotent on rerun, and the group is not undoable.
    release(&f, &vault).unwrap();
    assert_eq!(undo(&f, &vault).err(), Some(TransactionError::Conflict));
}

#[test]
fn a_lost_key_release_keeps_the_after_sides_of_a_completed_pending_group() {
    let (f, vault) = setup();
    crash_after(&f, &vault, GroupStep::Completed);
    lose_key(&vault);
    release(&f, &vault).unwrap();
    assert!(!exists(&f, POINTER));
    assert_eq!(f.bytes(CLAUDE), b"claude-new");
    assert_eq!(f.bytes(CODEX), b"codex-new");
    assert_eq!(f.bytes(CODEX_CONFIG), b"new = 2");
    release(&f, &vault).unwrap();
}

#[test]
fn a_group_release_changes_nothing_when_a_plaintext_target_drifted() {
    let (f, vault) = setup();
    crash_after(&f, &vault, GroupStep::Mutation(4));
    f.file(CLAUDE, b"edited");
    lose_key(&vault);
    assert_eq!(
        release(&f, &vault).err(),
        Some(TransactionError::RecoveryRequired)
    );
    assert!(exists(&f, POINTER));
    assert_eq!(f.bytes(CLAUDE), b"edited");
    assert!(exists(&f, CODEX));
}
