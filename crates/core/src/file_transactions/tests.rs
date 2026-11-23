//! Synthetic roots; fault injection never touches installed agents or keyrings.
mod process_abort;
use super::*;
use std::{
    fs,
    panic::{catch_unwind, AssertUnwindSafe},
};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("seiri-transaction-{}", unique_id()));
        fs::create_dir(&path).unwrap();
        fs::create_dir(path.join("seiri")).unwrap();
        fs::create_dir(path.join("claude")).unwrap();
        Self(path)
    }
    fn store(&self) -> FileTransactions {
        FileTransactions::open(&self.0.join("seiri"), &self.0.join("claude")).unwrap()
    }
    fn file(&self, path: &str, bytes: impl AsRef<[u8]>) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    fn bytes(&self, path: &str) -> Vec<u8> {
        fs::read(self.0.join(path)).unwrap()
    }
    fn pending(&self, id: &str) {
        self.file(
            "seiri/activation-pending.json",
            serde_json::to_vec(&Pending {
                skill_root: None,
                agent: None,
                id: id.into(),
                project: None,
                identity: None,
            })
            .unwrap(),
        );
    }
    fn change(&self, name: &str, before: Option<&[u8]>, after: Option<&[u8]>) -> FileChange {
        FileChange {
            target: TargetFile::Command { name: name.into() },
            expected: before.map(<[u8]>::to_vec),
            replacement: after.map(<[u8]>::to_vec),
        }
    }
    fn record_path(&self, id: &str) -> PathBuf {
        self.0.join("seiri/backups").join(id).join("activation")
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        assert_eq!(
            self.0.parent(),
            Some(std::env::temp_dir().canonicalize().unwrap().as_path())
        );
        assert!(self
            .0
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("seiri-transaction-"));
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn creates_replaces_deletes_and_undoes_exact_bytes_with_new_backup() {
    let f = Fixture::new();
    f.file("claude/commands/old.md", b"unknown original\r\n\0");
    f.file("claude/commands/remove.md", b"remove me\n");
    f.file("claude/commands/foreign.md", b"foreign untouched");
    let record = f
        .store()
        .apply(vec![
            f.change("new", None, Some(b"new bytes\n")),
            f.change("old", Some(b"unknown original\r\n\0"), Some(b"replacement")),
            f.change("remove", Some(b"remove me\n"), None),
        ])
        .unwrap();
    assert_eq!(record.files, 3);
    assert_eq!(f.bytes("claude/commands/new.md"), b"new bytes\n");
    assert!(!f.0.join("claude/commands/remove.md").exists());
    assert_eq!(
        fs::read(f.record_path(&record.id).join("before/1.bin")).unwrap(),
        b"unknown original\r\n\0"
    );
    assert!(!f.0.join("seiri/activation-pending.json").exists());
    let undo = f.store().undo(&record.id).unwrap();
    assert_ne!(undo.id, record.id);
    assert_eq!(f.bytes("claude/commands/old.md"), b"unknown original\r\n\0");
    assert_eq!(f.bytes("claude/commands/remove.md"), b"remove me\n");
    assert!(!f.0.join("claude/commands/new.md").exists());
    assert_eq!(
        fs::read(f.record_path(&undo.id).join("before/1.bin")).unwrap(),
        b"replacement"
    );
    assert_eq!(f.bytes("claude/commands/foreign.md"), b"foreign untouched");
}

#[test]
fn distinguishes_empty_file_from_absence_and_supports_binary_skill_files() {
    let f = Fixture::new();
    let record = f
        .store()
        .apply(vec![
            f.change("empty", None, Some(b"")),
            FileChange {
                target: TargetFile::Skill {
                    name: "sample".into(),
                    components: vec!["assets".into(), "binary.dat".into()],
                },
                expected: None,
                replacement: Some(vec![0, 255, 42]),
            },
            FileChange {
                target: TargetFile::Instructions,
                expected: None,
                replacement: Some(b"# Global\r\n".to_vec()),
            },
            FileChange {
                target: TargetFile::Agent {
                    name: "reviewer".into(),
                },
                expected: None,
                replacement: Some(b"# Reviewer".to_vec()),
            },
        ])
        .unwrap();
    assert_eq!(f.bytes("claude/commands/empty.md"), b"");
    assert_eq!(
        f.bytes("claude/skills/sample/assets/binary.dat"),
        [0, 255, 42]
    );
    f.store().undo(&record.id).unwrap();
    for path in [
        "claude/commands/empty.md",
        "claude/skills/sample/assets/binary.dat",
        "claude/CLAUDE.md",
        "claude/agents/reviewer.md",
    ] {
        assert!(!f.0.join(path).exists());
    }
}

#[test]
fn stale_expectations_and_noops_do_not_create_backups() {
    let f = Fixture::new();
    f.file("claude/commands/check.md", "actual");
    assert_eq!(
        f.store()
            .apply(vec![f.change("check", Some(b"stale"), Some(b"new"))])
            .err(),
        Some(TransactionError::Conflict)
    );
    assert_eq!(
        f.store()
            .apply(vec![f.change("check", Some(b"actual"), Some(b"actual"))])
            .err(),
        Some(TransactionError::NoChanges)
    );
    assert!(!f.0.join("seiri/backups").exists());
    assert_eq!(f.bytes("claude/commands/check.md"), b"actual");
}

#[test]
fn ordinary_mid_write_failure_rolls_back_every_file() {
    let f = Fixture::new();
    f.file("claude/commands/first.md", "original");
    let result = f.store().apply_with(
        vec![
            f.change("first", Some(b"original"), Some(b"new")),
            f.change("second", None, Some(b"new")),
        ],
        |index| {
            if index == 1 {
                Err(TransactionError::Unavailable)
            } else {
                Ok(())
            }
        },
    );
    assert_eq!(result.err(), Some(TransactionError::Unavailable));
    assert_eq!(f.bytes("claude/commands/first.md"), b"original");
    assert!(!f.0.join("claude/commands/second.md").exists());
    assert!(f.store().pending().unwrap().is_none());
}

#[test]
fn process_interruption_leaves_full_record_for_explicit_recovery() {
    let f = Fixture::new();
    f.file("claude/commands/first.md", "original");
    assert!(catch_unwind(AssertUnwindSafe(|| f.store().apply_with(
        vec![
            f.change("first", Some(b"original"), Some(b"new")),
            f.change("second", None, Some(b"new"))
        ],
        |index| {
            if index == 1 {
                panic!("synthetic interruption");
            }
            Ok(())
        }
    )))
    .is_err());
    let pending = f.store().pending().unwrap().unwrap();
    assert_eq!(f.bytes("claude/commands/first.md"), b"new");
    assert_eq!(
        f.store()
            .apply(vec![f.change("third", None, Some(b"data"))])
            .err(),
        Some(TransactionError::RecoveryRequired)
    );
    assert!(
        matches!(f.store().recover().unwrap(), Recovery::RolledBack(record) if record.id == pending.id)
    );
    assert_eq!(f.bytes("claude/commands/first.md"), b"original");
    assert!(matches!(
        f.store().recover().unwrap(),
        Recovery::NothingPending
    ));
    assert_eq!(
        f.store().undo(&pending.id).err(),
        Some(TransactionError::Invalid)
    );
}

#[test]
fn rollback_and_recovery_refuse_unknown_external_edits() {
    let f = Fixture::new();
    f.file("claude/commands/first.md", "original");
    let result = f.store().apply_with(
        vec![
            f.change("first", Some(b"original"), Some(b"new")),
            f.change("second", None, Some(b"new")),
        ],
        |index| {
            if index == 1 {
                f.file("claude/commands/first.md", "external");
                return Err(TransactionError::Unavailable);
            }
            Ok(())
        },
    );
    assert_eq!(result.err(), Some(TransactionError::RecoveryRequired));
    assert_eq!(
        f.store().recover().err(),
        Some(TransactionError::RecoveryRequired)
    );
    assert_eq!(f.bytes("claude/commands/first.md"), b"external");
    assert!(f.store().pending().unwrap().is_some());
    f.file("claude/commands/first.md", "new");
    assert!(matches!(
        f.store().recover().unwrap(),
        Recovery::RolledBack(_)
    ));
    assert_eq!(f.bytes("claude/commands/first.md"), b"original");
}

#[test]
fn completion_marker_recovery_only_cleans_the_pending_pointer() {
    let f = Fixture::new();
    let record = f
        .store()
        .apply(vec![f.change("new", None, Some(b"new"))])
        .unwrap();
    f.pending(&record.id);
    f.file("claude/commands/new.md", "subsequent external edit");
    assert!(
        matches!(f.store().recover().unwrap(), Recovery::Completed(result) if result.id == record.id)
    );
    assert_eq!(
        f.bytes("claude/commands/new.md"),
        b"subsequent external edit"
    );
    assert_eq!(
        f.store().undo(&record.id).err(),
        Some(TransactionError::Conflict)
    );
}

#[test]
fn os_lock_serializes_separate_instances_including_recovery() {
    let f = Fixture::new();
    let first = f.store();
    let second = f.store();
    let lock = first.lock().unwrap();
    assert_eq!(
        second
            .apply(vec![f.change("new", None, Some(b"new"))])
            .err(),
        Some(TransactionError::RecoveryRequired)
    );
    assert_eq!(
        second.recover().err(),
        Some(TransactionError::RecoveryRequired)
    );
    drop(lock);
    second
        .apply(vec![f.change("new", None, Some(b"new"))])
        .unwrap();
}

#[test]
fn rejects_duplicates_ancestors_unicode_and_credential_components_before_backups() {
    let f = Fixture::new();
    assert_eq!(
        f.store()
            .apply(vec![
                f.change("same", None, Some(b"one")),
                f.change("same", None, Some(b"two"))
            ])
            .err(),
        Some(TransactionError::Invalid)
    );
    let skill = |parts: &[&str]| FileChange {
        target: TargetFile::Skill {
            name: "sample".into(),
            components: parts.iter().map(|s| (*s).into()).collect(),
        },
        expected: None,
        replacement: Some(vec![]),
    };
    assert_eq!(
        f.store()
            .apply(vec![skill(&["a"]), skill(&["a-b"]), skill(&["a", "b"])])
            .err(),
        Some(TransactionError::Invalid)
    );
    assert_eq!(
        f.store()
            .apply(vec![skill(&["File"]), skill(&["file"])])
            .err(),
        Some(TransactionError::Invalid)
    );
    for parts in [
        &["../escape"][..],
        &[".env"],
        &["credentials.json"],
        &["nested", "..", "escape"],
        &["a:b"],
        &["e\u{301}.txt"],
        &["é.txt"],
        &["nul.txt"],
        &["LONGNA~1.TXT"],
    ] {
        assert_eq!(
            f.store().apply(vec![skill(parts)]).err(),
            Some(TransactionError::Invalid)
        );
    }
    assert!(!f.0.join("seiri/backups").exists());
}

#[test]
fn target_and_lock_hard_links_are_rejected_without_reading_or_writing_their_data() {
    let f = Fixture::new();
    f.file("sentinel", "protected synthetic data");
    fs::create_dir(f.0.join("claude/commands")).unwrap();
    fs::hard_link(f.0.join("sentinel"), f.0.join("claude/commands/linked.md")).unwrap();
    assert_eq!(
        f.store()
            .apply(vec![f.change("linked", None, Some(b"new"))])
            .err(),
        Some(TransactionError::Invalid)
    );
    fs::remove_file(f.0.join("seiri/activation.lock")).unwrap();
    fs::hard_link(f.0.join("sentinel"), f.0.join("seiri/activation.lock")).unwrap();
    assert_eq!(
        f.store()
            .apply(vec![f.change("new", None, Some(b"new"))])
            .err(),
        Some(TransactionError::Invalid)
    );
    assert_eq!(f.bytes("sentinel"), b"protected synthetic data");
}

#[test]
fn rejects_size_and_count_limits_before_opening_targets() {
    let f = Fixture::new();
    assert_eq!(
        f.store()
            .apply(vec![f.change(
                "new",
                None,
                Some(&vec![b'x'; 256 * 1024 + 1])
            )])
            .err(),
        Some(TransactionError::Limit)
    );
    let changes = (0..4097)
        .map(|i| f.change(&format!("item-{i}"), None, Some(b"")))
        .collect();
    assert_eq!(
        f.store().apply(changes).err(),
        Some(TransactionError::Limit)
    );
    let changes = (0..33)
        .map(|i| FileChange {
            target: TargetFile::Skill {
                name: "sample".into(),
                components: vec![format!("file-{i}")],
            },
            expected: Some(vec![0; 1024 * 1024]),
            replacement: Some(vec![1; 1024 * 1024]),
        })
        .collect();
    assert_eq!(
        f.store().apply(changes).err(),
        Some(TransactionError::Limit)
    );
    assert!(!f.0.join("seiri/backups").exists());
}

#[test]
fn corrupt_record_targets_lengths_and_marker_combinations_fail_closed() {
    let f = Fixture::new();
    let record = f
        .store()
        .apply(vec![f.change("new", None, Some(b"new"))])
        .unwrap();
    let path = f.record_path(&record.id).join("manifest.json");
    let original = fs::read(&path).unwrap();
    let mut value: serde_json::Value = serde_json::from_slice(&original).unwrap();
    value["entries"][0]["target"] =
        serde_json::json!({"kind":"skill", "name":"sample", "components":["..", "escape"]});
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    assert_eq!(
        f.store().undo(&record.id).err(),
        Some(TransactionError::Invalid)
    );
    fs::write(&path, &original).unwrap();
    fs::write(f.record_path(&record.id).join("after/0.bin"), "corrupt").unwrap();
    assert!(f.store().undo(&record.id).is_err());
    fs::write(f.record_path(&record.id).join("after/0.bin"), "new").unwrap();
    fs::write(f.record_path(&record.id).join("rolled-back"), "1").unwrap();
    f.pending(&record.id);
    assert_eq!(
        f.store().recover().err(),
        Some(TransactionError::RecoveryRequired)
    );
    assert_eq!(f.bytes("claude/commands/new.md"), b"new");
    assert_eq!(
        f.store().undo("../escape").err(),
        Some(TransactionError::RecoveryRequired)
    );
}

#[test]
fn malformed_pending_pointer_blocks_all_operations() {
    let f = Fixture::new();
    f.file("seiri/activation-pending.json", r#"{"id":"../../outside"}"#);
    assert_eq!(
        f.store()
            .apply(vec![f.change("new", None, Some(b"new"))])
            .err(),
        Some(TransactionError::RecoveryRequired)
    );
    assert_eq!(
        f.store().recover().err(),
        Some(TransactionError::RecoveryRequired)
    );
    assert!(!f.0.join("claude/commands").exists());
}

#[cfg(windows)]
#[test]
fn junctions_in_target_parents_and_backup_roots_are_rejected() {
    use std::os::windows::process::CommandExt;
    let f = Fixture::new();
    fs::create_dir(f.0.join("outside")).unwrap();
    for path in ["claude/commands", "seiri/backups"] {
        let output = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(f.0.join(path))
            .arg(f.0.join("outside"))
            .creation_flags(0x08000000)
            .output()
            .unwrap();
        assert!(output.status.success());
    }
    assert!(f
        .store()
        .apply(vec![f.change("new", None, Some(b"new"))])
        .is_err());
    assert!(fs::read_dir(f.0.join("outside")).unwrap().next().is_none());
}

#[test]
fn pending_publication_interruption_keeps_a_single_link_and_recovers() {
    let f = Fixture::new();
    let record = f
        .store()
        .apply(vec![f.change("new", None, Some(b"new"))])
        .unwrap();
    // Reconstruct the prepared-before-first-write state from its complete archive.
    fs::remove_file(f.record_path(&record.id).join("completed")).unwrap();
    fs::remove_file(f.0.join("claude/commands/new.md")).unwrap();
    let store = f.store();
    let pointer = serde_json::to_vec(&Pending {
        skill_root: None,
        agent: None,
        id: record.id.clone(),
        project: None,
        identity: None,
    })
    .unwrap();
    assert!(catch_unwind(AssertUnwindSafe(|| atomic_file_with(
        &store.seiri,
        PENDING,
        &pointer,
        true,
        || panic!("interrupted after pending rename")
    )))
    .is_err());
    assert_eq!(
        cap_fs_ext::MetadataExt::nlink(&store.seiri.symlink_metadata(PENDING).unwrap()),
        1
    );
    assert_eq!(store.pending().unwrap().unwrap().id, record.id);
    assert!(matches!(store.recover().unwrap(), Recovery::RolledBack(_)));
    assert!(!f.0.join("claude/commands/new.md").exists());
}

#[test]
fn marker_publication_interruption_remains_readable_for_recovery() {
    for marker_name in ["completed", "rolled-back"] {
        let f = Fixture::new();
        let record = f
            .store()
            .apply(vec![f.change("new", None, Some(b"new"))])
            .unwrap();
        fs::remove_file(f.record_path(&record.id).join("completed")).unwrap();
        if marker_name == "rolled-back" {
            fs::remove_file(f.0.join("claude/commands/new.md")).unwrap();
        }
        f.pending(&record.id);
        let store = f.store();
        let record_dir = safe_fs::open_root(&f.record_path(&record.id)).unwrap();
        assert!(catch_unwind(AssertUnwindSafe(|| atomic_file_with(
            &record_dir,
            marker_name,
            b"1",
            true,
            || panic!("interrupted after marker rename")
        )))
        .is_err());
        assert_eq!(
            cap_fs_ext::MetadataExt::nlink(&record_dir.symlink_metadata(marker_name).unwrap()),
            1
        );
        assert!(marker(&record_dir, marker_name).unwrap());
        match store.recover().unwrap() {
            Recovery::Completed(_) => assert_eq!(marker_name, "completed"),
            Recovery::RolledBack(_) => assert_eq!(marker_name, "rolled-back"),
            Recovery::NothingPending => panic!("pending record disappeared"),
        }
    }
}

#[cfg(unix)]
#[test]
fn linked_target_and_lock_files_are_rejected() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    fs::create_dir(f.0.join("claude/commands")).unwrap();
    symlink("missing", f.0.join("claude/commands/linked.md")).unwrap();
    assert_eq!(
        f.store()
            .apply(vec![f.change("linked", None, Some(b"new"))])
            .err(),
        Some(TransactionError::Invalid)
    );
    fs::remove_file(f.0.join("seiri/activation.lock")).unwrap();
    symlink("missing", f.0.join("seiri/activation.lock")).unwrap();
    assert!(f
        .store()
        .apply(vec![f.change("new", None, Some(b"new"))])
        .is_err());
}

#[test]
fn agent_files_and_fixed_seiri_state_recover_together() {
    let f = Fixture::new();
    f.file("claude/activation-state.json", "foreign file must remain");
    let changes = vec![
        f.change("first", None, Some(b"new")),
        FileChange {
            target: TargetFile::ActivationState,
            expected: None,
            replacement: Some(b"synthetic state".to_vec()),
        },
        f.change("last", None, Some(b"last")),
    ];
    assert!(catch_unwind(AssertUnwindSafe(|| f.store().apply_with(
        changes,
        |index| {
            if index == 2 {
                panic!("interrupt after ownership state write");
            }
            Ok(())
        }
    )))
    .is_err());
    assert_eq!(f.bytes("seiri/activation-state.json"), b"synthetic state");
    f.store().recover().unwrap();
    assert!(!f.0.join("seiri/activation-state.json").exists());
    assert!(!f.0.join("claude/commands/first.md").exists());
    assert_eq!(
        f.bytes("claude/activation-state.json"),
        b"foreign file must remain"
    );
}

#[test]
fn legacy_v1_file_records_remain_readable_but_cannot_target_internal_state() {
    let f = Fixture::new();
    let record = f
        .store()
        .apply(vec![f.change("first", None, Some(b"new"))])
        .unwrap();
    let path = f.record_path(&record.id).join("manifest.json");
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    manifest["version"] = serde_json::json!(1);
    fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    f.store().undo(&record.id).unwrap();
    manifest["entries"][0]["target"] = serde_json::json!({"kind":"activationState"});
    fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert_eq!(
        f.store().undo(&record.id).err(),
        Some(TransactionError::Invalid)
    );
}

fn link(name: &str, before: Option<&str>, after: Option<&str>) -> FileChange {
    FileChange {
        target: TargetFile::SkillLink { name: name.into() },
        expected: before.map(|id| id.as_bytes().to_vec()),
        replacement: after.map(|id| id.as_bytes().to_vec()),
    }
}
fn snapshot(store: &FileTransactions) -> String {
    let id = unique_id();
    store
        .write_snapshot(
            &id,
            "demo",
            &[(vec!["SKILL.md".into()], id.as_bytes().to_vec())],
        )
        .unwrap();
    id
}
fn linked(store: &FileTransactions) -> Option<String> {
    store
        .read(&TargetFile::SkillLink {
            name: "demo".into(),
        })
        .unwrap()
        .map(|bytes| String::from_utf8(bytes).unwrap())
}

#[cfg(unix)]
fn link_path(f: &Fixture) -> PathBuf {
    f.0.join("claude/skills/demo")
}

#[cfg(unix)]
#[test]
fn links_are_created_replaced_removed_and_undone() {
    let f = Fixture::new();
    let store = f.store();
    let (a, b) = (snapshot(&store), snapshot(&store));
    let first = store.apply(vec![link("demo", None, Some(&a))]).unwrap();
    assert_eq!(linked(&store).as_deref(), Some(a.as_str()));
    let second = store
        .apply(vec![
            f.change("other", None, Some(b"new")),
            link("demo", Some(&a), Some(&b)),
        ])
        .unwrap();
    assert_eq!(linked(&store).as_deref(), Some(b.as_str()));
    let third = store.apply(vec![link("demo", Some(&b), None)]).unwrap();
    assert_eq!(linked(&store), None);
    // The snapshots stay; only the link entry was removed.
    assert!(f
        .0
        .join("seiri/active")
        .join(&a)
        .join("skills/demo/SKILL.md")
        .exists());
    assert!(f
        .0
        .join("seiri/active")
        .join(&b)
        .join("skills/demo/SKILL.md")
        .exists());
    store.undo(&third.id).unwrap();
    assert_eq!(linked(&store).as_deref(), Some(b.as_str()));
    store.undo(&second.id).unwrap();
    assert_eq!(linked(&store).as_deref(), Some(a.as_str()));
    assert!(!f.0.join("claude/commands/other.md").exists());
    store.undo(&first.id).unwrap();
    assert_eq!(linked(&store), None);
}

#[cfg(unix)]
fn alternate_root_spelling(path: &Path) -> PathBuf {
    path.join(".")
}

/// The fixture root is canonical, so on Windows it already has the verbatim prefix.
#[cfg(windows)]
fn alternate_root_spelling(path: &Path) -> PathBuf {
    let text = path.display().to_string();
    match text.strip_prefix(r"\\?\") {
        Some(plain) => PathBuf::from(plain),
        None => PathBuf::from(format!(r"\\?\{text}")),
    }
}

/// `Path::join` resolves `..` on a Windows verbatim path, so build the spelling as text
/// from the non-verbatim form to keep the `..` component.
fn with_parent_component(path: &Path, name: &str) -> PathBuf {
    let text = path.display().to_string();
    let plain = text.strip_prefix(r"\\?\").unwrap_or(&text);
    let sep = std::path::MAIN_SEPARATOR;
    let spelled = PathBuf::from(format!("{plain}{sep}{name}{sep}..{sep}{name}"));
    assert!(spelled
        .components()
        .any(|part| part == std::path::Component::ParentDir));
    spelled
}

#[test]
fn links_root_with_parent_component_is_refused() {
    let f = Fixture::new();
    assert!(matches!(
        FileTransactions::open(
            &with_parent_component(&f.0, "seiri"),
            &with_parent_component(&f.0, "claude")
        ),
        Err(TransactionError::Unavailable)
    ));
}

#[test]
fn links_round_trip_when_the_root_is_spelled_differently() {
    let f = Fixture::new();
    let plain_store = f.store();
    let (a, b) = (snapshot(&plain_store), snapshot(&plain_store));
    let odd = FileTransactions::open(
        &alternate_root_spelling(&f.0.join("seiri")),
        &alternate_root_spelling(&f.0.join("claude")),
    )
    .unwrap();
    assert_eq!(odd.active, plain_store.active);
    assert_eq!(odd.claude_skills, plain_store.claude_skills);
    odd.apply(vec![link("demo", None, Some(&a))]).unwrap();
    // Read back through both spellings.
    assert_eq!(linked(&plain_store).as_deref(), Some(a.as_str()));
    assert_eq!(linked(&odd).as_deref(), Some(a.as_str()));
    plain_store
        .apply(vec![link("demo", Some(&a), Some(&b))])
        .unwrap();
    assert_eq!(linked(&odd).as_deref(), Some(b.as_str()));
    odd.apply(vec![link("demo", Some(&b), Some(&a))]).unwrap();
    assert_eq!(linked(&plain_store).as_deref(), Some(a.as_str()));
    assert_eq!(linked(&odd).as_deref(), Some(a.as_str()));
}

#[cfg(unix)]
#[test]
fn a_link_to_a_missing_snapshot_is_refused_before_any_change() {
    let f = Fixture::new();
    let store = f.store();
    let missing = unique_id();
    let result = store.apply(vec![
        f.change("other", None, Some(b"new")),
        link("demo", None, Some(&missing)),
    ]);
    assert!(result.is_err());
    assert!(!f.0.join("claude/commands/other.md").exists());
    assert!(fs::symlink_metadata(link_path(&f)).is_err());
    assert!(store.pending().unwrap().is_none() || store.recover().is_ok());
    assert!(fs::symlink_metadata(link_path(&f)).is_err());
}

#[cfg(unix)]
#[test]
fn a_foreign_link_or_folder_is_never_removed() {
    let f = Fixture::new();
    let store = f.store();
    let a = snapshot(&store);
    fs::create_dir_all(f.0.join("claude/skills")).unwrap();
    fs::create_dir_all(f.0.join("elsewhere")).unwrap();
    std::os::unix::fs::symlink(f.0.join("elsewhere"), link_path(&f)).unwrap();
    assert!(store.apply(vec![link("demo", Some(&a), None)]).is_err());
    assert!(fs::symlink_metadata(link_path(&f))
        .unwrap()
        .file_type()
        .is_symlink());
    assert!(f.0.join("elsewhere").exists());
}

#[cfg(unix)]
#[test]
fn recovery_rolls_back_an_interrupted_link_change() {
    let f = Fixture::new();
    let store = f.store();
    let (a, b) = (snapshot(&store), snapshot(&store));
    store.apply(vec![link("demo", None, Some(&a))]).unwrap();
    assert!(catch_unwind(AssertUnwindSafe(|| store.apply_with(
        vec![
            link("demo", Some(&a), Some(&b)),
            f.change("last", None, Some(b"last")),
        ],
        |index| {
            if index == 1 {
                panic!("interrupt after the link write");
            }
            Ok(())
        }
    )))
    .is_err());
    assert_eq!(linked(&store).as_deref(), Some(b.as_str()));
    assert!(matches!(store.recover().unwrap(), Recovery::RolledBack(_)));
    assert_eq!(linked(&store).as_deref(), Some(a.as_str()));
    assert!(!f.0.join("claude/commands/last.md").exists());
    assert!(store.pending().unwrap().is_none());
}

#[cfg(unix)]
#[test]
fn recovery_finishes_a_link_removed_before_the_new_link_was_created() {
    let f = Fixture::new();
    let store = f.store();
    let (a, b) = (snapshot(&store), snapshot(&store));
    store.apply(vec![link("demo", None, Some(&a))]).unwrap();
    assert!(catch_unwind(AssertUnwindSafe(|| store.apply_with(
        vec![
            link("demo", Some(&a), Some(&b)),
            f.change("last", None, Some(b"last")),
        ],
        |index| {
            if index == 1 {
                panic!("interrupt after the link write");
            }
            Ok(())
        }
    )))
    .is_err());
    // Simulate a crash between the removal and the creation of the new link.
    fs::remove_file(link_path(&f)).unwrap();
    assert!(matches!(store.recover().unwrap(), Recovery::RolledBack(_)));
    assert_eq!(linked(&store).as_deref(), Some(a.as_str()));
}

#[cfg(unix)]
#[test]
fn recovery_does_not_recreate_an_unchanged_link_the_user_deleted() {
    let f = Fixture::new();
    let store = f.store();
    let a = snapshot(&store);
    store.apply(vec![link("demo", None, Some(&a))]).unwrap();
    assert!(catch_unwind(AssertUnwindSafe(|| store.apply_with(
        vec![
            link("demo", Some(&a), Some(&a)),
            f.change("one", None, Some(b"one")),
            f.change("two", None, Some(b"two")),
        ],
        |index| {
            if index == 2 {
                panic!("interrupt");
            }
            Ok(())
        }
    )))
    .is_err());
    fs::remove_file(link_path(&f)).unwrap();
    assert_eq!(
        store.recover().err(),
        Some(TransactionError::RecoveryRequired)
    );
    assert_eq!(linked(&store), None);
    assert!(store.pending().unwrap().is_some());
}

#[test]
fn a_foreign_skill_folder_is_a_link_conflict_and_stays() {
    let f = Fixture::new();
    f.file("claude/skills/demo/SKILL.md", "mine");
    let store = f.store();
    let a = snapshot(&store);
    let target = TargetFile::SkillLink {
        name: "demo".into(),
    };
    assert_eq!(store.read(&target).err(), Some(TransactionError::Conflict));
    assert!(store.apply(vec![link("demo", None, Some(&a))]).is_err());
    assert_eq!(f.bytes("claude/skills/demo/SKILL.md"), b"mine");
    assert!(store
        .write_snapshot(&a, "demo", &[(vec!["x.md".into()], vec![])])
        .is_err());
}

#[test]
fn settings_targets_need_manifest_version_4() {
    let f = Fixture::new();
    f.file("claude/settings.json", "{}");
    let store = f.store();
    let record = store
        .apply(vec![FileChange {
            target: TargetFile::Settings,
            expected: Some(b"{}".to_vec()),
            replacement: Some(b"{\"model\": \"sonnet\"}".to_vec()),
        }])
        .unwrap();
    assert_eq!(f.bytes("claude/settings.json"), b"{\"model\": \"sonnet\"}");
    let manifest = f.record_path(&record.id).join("manifest.json");
    let text = fs::read_to_string(&manifest).unwrap();
    fs::write(&manifest, text.replace("\"version\":5", "\"version\":3")).unwrap();
    assert_eq!(
        store.undo(&record.id).err(),
        Some(TransactionError::Invalid)
    );
    fs::write(&manifest, text).unwrap();
    store.undo(&record.id).unwrap();
    assert_eq!(f.bytes("claude/settings.json"), b"{}");
}

#[test]
fn link_targets_need_manifest_version_3_and_a_snapshot_id() {
    let f = Fixture::new();
    let store = f.store();
    let a = snapshot(&store);
    assert_eq!(
        store.apply(vec![link("demo", None, Some("../x"))]).err(),
        Some(TransactionError::Invalid)
    );
    store.apply(vec![link("demo", None, Some(&a))]).unwrap();
    assert_eq!(linked(&store).as_deref(), Some(a.as_str()));
}

#[test]
fn a_stale_expected_value_blocks_the_rename_and_the_removal() {
    let f = Fixture::new();
    f.file("claude/commands/check.md", "claude wrote this");
    let store = f.store();
    let target = TargetFile::Command {
        name: "check".into(),
    };
    let stale = Some(b"seiri checked this".to_vec());
    assert_eq!(
        store.write(&target, Some(b"new"), &stale),
        Err(TransactionError::Conflict)
    );
    assert_eq!(
        store.write(&target, None, &stale),
        Err(TransactionError::Conflict)
    );
    assert_eq!(f.bytes("claude/commands/check.md"), b"claude wrote this");
    let left: Vec<_> = fs::read_dir(f.0.join("claude/commands"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(left, ["check.md"]);
}

#[derive(Default)]
struct KeyVault(std::sync::Mutex<Option<[u8; 32]>>);
impl crate::mcp::SecretReader for KeyVault {
    fn read(&self, _: &str) -> Result<Zeroizing<Vec<u8>>, crate::mcp::SecretReadError> {
        Err(crate::mcp::SecretReadError)
    }
}
impl crate::backup_crypto::BackupKeys for KeyVault {
    fn backup_key(
        &self,
        create: bool,
    ) -> Result<Zeroizing<[u8; 32]>, crate::backup_crypto::BackupKeyError> {
        let mut key = self.0.lock().unwrap();
        if key.is_none() && create {
            *key = Some([9; 32]);
        }
        key.map(Zeroizing::new)
            .ok_or(crate::backup_crypto::BackupKeyError)
    }
}

#[test]
fn a_lost_key_never_creates_a_second_key_and_recovery_skips_the_mcp_file() {
    let f = Fixture::new();
    f.file("claude/commands/first.md", "original");
    let vault = Arc::new(KeyVault::default());
    let store =
        FileTransactions::open_with_keys(&f.0.join("seiri"), &f.0.join("claude"), vault.clone())
            .unwrap();
    assert!(catch_unwind(AssertUnwindSafe(|| store.apply_with(
        vec![
            f.change("first", Some(b"original"), Some(b"new")),
            FileChange {
                target: TargetFile::McpConfig,
                expected: None,
                replacement: Some(b"{\"mcpServers\": {}}".to_vec()),
            },
            f.change("second", None, Some(b"new")),
        ],
        |index| {
            if index == 2 {
                panic!("synthetic interruption");
            }
            Ok(())
        }
    )))
    .is_err());
    assert!(f.0.join("seiri/backup-key-in-use").exists());
    *vault.0.lock().unwrap() = None;
    assert_eq!(
        store.backup_key(true).err(),
        Some(TransactionError::Keyring)
    );
    assert!(vault.0.lock().unwrap().is_none());
    assert_eq!(
        store.recover().err(),
        Some(TransactionError::RecoveryRequired)
    );
    assert!(store.pending_key_missing().unwrap());
    assert!(matches!(
        store.recover_without_mcp().unwrap(),
        Recovery::RolledBack(_)
    ));
    assert_eq!(f.bytes("claude/commands/first.md"), b"original");
    assert_eq!(f.bytes(".claude.json"), b"{\"mcpServers\": {}}");
    assert!(!store.pending_key_missing().unwrap());
    assert!(store.backup_key_unreadable().unwrap());
    store.release_mcp_marker().unwrap();
    assert!(!f.0.join("seiri/backup-key-in-use").exists());
    store.backup_key(true).unwrap();
    assert!(vault.0.lock().unwrap().is_some());
    assert_eq!(
        store.release_mcp_marker(),
        Err(TransactionError::Conflict),
        "a working key is never released"
    );
    assert!(f.0.join("seiri/backup-key-in-use").exists());
}

#[test]
fn legacy_key_release_refuses_any_codex_state_before_touching_other_scopes() {
    let f = Fixture::new();
    f.file("seiri/backup-key-in-use", "1");
    f.file("seiri/codex-activation-state.json", "unreadable state");
    let vault = Arc::new(KeyVault::default());
    let store =
        FileTransactions::open_with_keys(&f.0.join("seiri"), &f.0.join("claude"), vault.clone())
            .unwrap();
    assert!(matches!(
        store.release_mcp_marker(),
        Err(TransactionError::RecoveryRequired)
    ));
    assert!(crate::activation_apply::release_mcp_with_vault(
        &f.0.join("seiri"),
        &f.0.join("claude"),
        true,
        vault
    )
    .is_err());
    assert_eq!(f.bytes("seiri/backup-key-in-use"), b"1");
    assert_eq!(
        f.bytes("seiri/codex-activation-state.json"),
        b"unreadable state"
    );
}

mod antigravity;
mod antigravity_release;
mod codex;
mod group;
mod group_pointer_compatibility;

#[cfg(unix)]
#[test]
fn skill_link_operations_keep_the_open_parent_after_path_swap() {
    let f = Fixture::new();
    let store = f.store();
    let id = unique_id();
    store
        .write_snapshot(
            &id,
            "demo",
            &[(vec!["SKILL.md".into()], b"fixture".to_vec())],
        )
        .unwrap();
    fs::create_dir_all(f.0.join("claude/skills")).unwrap();
    fs::create_dir_all(f.0.join("outside")).unwrap();
    let parent = child(&store.claude, "skills", false).unwrap();
    fs::rename(f.0.join("claude/skills"), f.0.join("claude/old-skills")).unwrap();
    std::os::unix::fs::symlink(f.0.join("outside"), f.0.join("claude/skills")).unwrap();
    store
        .write_link_at(
            &parent,
            &store.claude_skills,
            "demo",
            Some(id.as_bytes()),
            &None,
        )
        .unwrap();
    // The link lands in the folder the handle was opened on, never in the swapped path.
    assert!(!f.0.join("outside/demo").exists());
    assert!(fs::symlink_metadata(f.0.join("claude/old-skills/demo"))
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(
        store.read_link_at(&parent, "demo").unwrap(),
        Some(id.into_bytes())
    );
}
