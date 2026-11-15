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
fn profile_roots_must_exist_and_not_overlap() {
    let f = Fixture::new();
    let seiri = f.0.join("seiri");
    let codex = f.0.join("codex");
    let agents = f.0.join("agents-root");
    let claude = f.0.join("claude");
    let home = f.0.join("home");
    for path in [&codex, &agents, &claude, &home] {
        fs::create_dir_all(path).unwrap();
    }
    let captured = CodexProfileRoots::capture(&seiri, &codex, &agents, &claude, &home).unwrap();
    assert!(captured.recheck().is_ok());
    fs::create_dir(agents.join("skills")).unwrap();
    assert!(matches!(
        captured.recheck(),
        Err(TransactionError::Conflict)
    ));
    fs::remove_dir(agents.join("skills")).unwrap();
    let captured = CodexProfileRoots::capture(&seiri, &codex, &agents, &claude, &home)
        .unwrap()
        .create_skills_for_profile()
        .unwrap();
    assert!(captured.recheck().is_ok());
    fs::rename(agents.join("skills"), agents.join("old-skills")).unwrap();
    fs::create_dir(agents.join("skills")).unwrap();
    assert!(matches!(
        captured.recheck(),
        Err(TransactionError::Conflict)
    ));
    let captured = CodexProfileRoots::capture(&seiri, &codex, &agents, &claude, &home).unwrap();
    assert!(CodexProfileRoots::capture(&seiri, &codex, &codex, &claude, &home).is_err());
    let nested = codex.join("nested");
    fs::create_dir(&nested).unwrap();
    assert!(CodexProfileRoots::capture(&seiri, &codex, &nested, &claude, &home).is_err());
    assert!(
        CodexProfileRoots::capture(&seiri, &codex, &f.0.join("missing"), &claude, &home).is_err()
    );
    assert!(CodexProfileRoots::capture(&seiri, &codex, &home, &claude, &home).is_err());
    assert!(
        CodexProfileRoots::capture(&seiri, Path::new("relative"), &agents, &claude, &home).is_err()
    );
    #[cfg(unix)]
    {
        let linked = f.0.join("linked-agents");
        std::os::unix::fs::symlink(&agents, &linked).unwrap();
        assert!(CodexProfileRoots::capture(&seiri, &codex, &linked, &claude, &home).is_err());
    }
    fs::rename(&agents, f.0.join("original-agents")).unwrap();
    fs::create_dir(&agents).unwrap();
    assert!(matches!(
        captured.recheck(),
        Err(TransactionError::Conflict)
    ));
}

#[test]
fn profile_scope_binds_skills_identity_in_journal_and_rejects_replacement() {
    let f = Fixture::new();
    for name in ["codex", "agents-root", "claude", "home"] {
        fs::create_dir_all(f.0.join(name)).unwrap();
    }
    let roots = CodexProfileRoots::capture(
        &f.0.join("seiri"),
        &f.0.join("codex"),
        &f.0.join("agents-root"),
        &f.0.join("claude"),
        &f.0.join("home"),
    )
    .unwrap();
    let vault = Arc::new(KeyVault::default());
    let store = FileTransactions::open_codex_profile_with_keys(roots, vault.clone()).unwrap();
    let record = store.apply(vec![change(None, Some(b"after"))]).unwrap();
    let manifest_path = f.record_path(&record.id).join("manifest.json");
    let original = fs::read(&manifest_path).unwrap();
    let mut manifest: serde_json::Value = serde_json::from_slice(&original).unwrap();
    assert!(manifest["skill_root"]["skills"].is_null());
    assert!(manifest["skill_root"]["agents"].is_array());
    manifest["skill_root"]
        .as_object_mut()
        .unwrap()
        .remove("skills");
    fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert!(matches!(
        store.undo(&record.id),
        Err(TransactionError::Invalid)
    ));
    fs::write(&manifest_path, original).unwrap();
    fs::create_dir(f.0.join("agents-root/skills")).unwrap();
    assert!(matches!(
        store.undo(&record.id),
        Err(TransactionError::Conflict)
    ));
    assert_eq!(f.bytes("codex/config.toml"), b"after");
}

#[test]
fn profile_pending_pointer_accepts_maximum_root_identities() {
    let f = Fixture::new();
    let store = store(&f, Arc::new(KeyVault::default()));
    let pointer = Pending {
        agent: Some(TransactionAgent::Codex),
        project: None,
        identity: Some((u64::MAX, u64::MAX)),
        skill_root: Some(crate::file_transactions::codex::SkillRootBinding {
            agents: (u64::MAX, u64::MAX),
            skills: Some((u64::MAX, u64::MAX)),
        }),
        id: format!("{}-{}-{}", "1".repeat(26), "2".repeat(26), "3".repeat(26)),
    };
    let bytes = serde_json::to_vec(&pointer).unwrap();
    assert!(bytes.len() > 256 && bytes.len() <= 512);
    f.file("seiri/activation-pending.json", bytes);
    assert!(store.pending().unwrap().is_some());
}

#[test]
fn profile_plaintext_targets_are_scoped_and_undo_together() {
    let f = Fixture::new();
    for name in ["codex", "agents-root/skills", "claude", "home"] {
        fs::create_dir_all(f.0.join(name)).unwrap();
    }
    let roots = CodexProfileRoots::capture(
        &f.0.join("seiri"),
        &f.0.join("codex"),
        &f.0.join("agents-root"),
        &f.0.join("claude"),
        &f.0.join("home"),
    )
    .unwrap();
    let store =
        FileTransactions::open_codex_profile_with_keys(roots, Arc::new(KeyVault::default()))
            .unwrap();
    let changes = vec![
        FileChange {
            target: TargetFile::CodexInstructions,
            expected: None,
            replacement: Some(b"instructions".to_vec()),
        },
        FileChange {
            target: TargetFile::CodexSkill {
                name: "skill".into(),
                components: vec!["SKILL.md".into()],
            },
            expected: None,
            replacement: Some(b"skill".to_vec()),
        },
        FileChange {
            target: TargetFile::CodexState,
            expected: None,
            replacement: Some(b"state".to_vec()),
        },
        change(None, Some(b"config")),
    ];
    let record = store.apply(changes).unwrap();
    assert_eq!(f.bytes("codex/AGENTS.md"), b"instructions");
    assert_eq!(f.bytes("agents-root/skills/skill/SKILL.md"), b"skill");
    assert_eq!(f.bytes("seiri/codex-activation-state.json"), b"state");
    store.undo(&record.id).unwrap();
    assert!(!f.0.join("codex/AGENTS.md").exists());
    assert!(!f.0.join("agents-root/skills/skill/SKILL.md").exists());
    assert!(!f.0.join("seiri/codex-activation-state.json").exists());
}

#[test]
fn profile_skill_link_creation_is_blocked_and_rejects_foreign_entry() {
    let f = Fixture::new();
    for name in ["codex", "agents-root/skills", "claude", "home"] {
        fs::create_dir_all(f.0.join(name)).unwrap();
    }
    let roots = CodexProfileRoots::capture(
        &f.0.join("seiri"),
        &f.0.join("codex"),
        &f.0.join("agents-root"),
        &f.0.join("claude"),
        &f.0.join("home"),
    )
    .unwrap();
    let store =
        FileTransactions::open_codex_profile_with_keys(roots, Arc::new(KeyVault::default()))
            .unwrap();
    let id = unique_id();
    store
        .write_snapshot(
            &id,
            "skill",
            &[(vec!["SKILL.md".into()], b"skill".to_vec())],
        )
        .unwrap();
    let target = TargetFile::CodexSkillLink {
        name: "skill".into(),
    };
    let result = store.apply(vec![FileChange {
        target: target.clone(),
        expected: None,
        replacement: Some(id.as_bytes().to_vec()),
    }]);
    assert_eq!(result.err(), Some(TransactionError::SkillLinkUnavailable));
    assert_eq!(store.read(&target).unwrap(), None);
    fs::create_dir(f.0.join("agents-root/skills/skill")).unwrap();
    assert!(matches!(
        store.read(&target),
        Err(TransactionError::Conflict)
    ));
}

#[test]
fn lost_key_release_rolls_back_profile_plaintext_without_reading_config() {
    let f = Fixture::new();
    for name in ["codex", "agents-root", "claude", "home"] {
        fs::create_dir_all(f.0.join(name)).unwrap();
    }
    f.file("codex/config.toml", "before");
    f.file("codex/AGENTS.md", "old");
    let roots = CodexProfileRoots::capture(
        &f.0.join("seiri"),
        &f.0.join("codex"),
        &f.0.join("agents-root"),
        &f.0.join("claude"),
        &f.0.join("home"),
    )
    .unwrap();
    let vault = Arc::new(KeyVault::default());
    let store = FileTransactions::open_codex_profile_with_keys(roots, vault.clone()).unwrap();
    assert!(catch_unwind(AssertUnwindSafe(|| {
        let _ = store.apply_with(
            vec![
                change(Some(b"before"), Some(b"after")),
                FileChange {
                    target: TargetFile::CodexInstructions,
                    expected: Some(b"old".to_vec()),
                    replacement: Some(b"new".to_vec()),
                },
                FileChange {
                    target: TargetFile::CodexState,
                    expected: None,
                    replacement: Some(b"state".to_vec()),
                },
            ],
            |index| {
                if index == 2 {
                    panic!("synthetic interruption");
                }
                Ok(())
            },
        );
    }))
    .is_err());
    *vault.0.lock().unwrap() = None;
    store.release_codex_pending(true).unwrap();
    assert_eq!(f.bytes("codex/AGENTS.md"), b"old");
    assert_eq!(f.bytes("codex/config.toml"), b"after");
    assert!(!f.0.join("seiri/codex-activation-state.json").exists());
    store.release_codex_pending(true).unwrap();
}

#[cfg(unix)]
#[test]
fn lost_key_release_blocks_link_journals_before_any_cleanup_or_restoration() {
    for phase in ["pending", "completed", "released", "rolled-back", "both"] {
        let f = Fixture::new();
        for name in ["codex", "agents-root/skills", "claude", "home"] {
            fs::create_dir_all(f.0.join(name)).unwrap();
        }
        let roots = CodexProfileRoots::capture(
            &f.0.join("seiri"),
            &f.0.join("codex"),
            &f.0.join("agents-root"),
            &f.0.join("claude"),
            &f.0.join("home"),
        )
        .unwrap();
        let vault = Arc::new(KeyVault::default());
        let store = FileTransactions::open_codex_profile_with_keys(roots, vault.clone()).unwrap();
        let id = unique_id();
        store
            .write_snapshot(
                &id,
                "skill",
                &[(vec!["SKILL.md".into()], b"snapshot".to_vec())],
            )
            .unwrap();
        f.file("codex/config.toml", "before");
        assert!(catch_unwind(AssertUnwindSafe(|| {
            let _ = store.apply_with(
                vec![
                    change(Some(b"before"), Some(b"after")),
                    FileChange {
                        target: TargetFile::CodexInstructions,
                        expected: None,
                        replacement: Some(id.as_bytes().to_vec()),
                    },
                    FileChange {
                        target: TargetFile::CodexState,
                        expected: None,
                        replacement: Some(b"state".to_vec()),
                    },
                ],
                |index| {
                    if index == 2 {
                        panic!("synthetic interruption")
                    }
                    Ok(())
                },
            );
        }))
        .is_err());
        let pending = store.pending().unwrap().unwrap();
        let record = f.record_path(&pending.id);
        let manifest_path = record.join("manifest.json");
        let mut manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
        manifest["entries"][1]["target"] =
            serde_json::json!({"kind":"codexSkillLink", "name":"skill"});
        fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        std::os::unix::fs::symlink(
            f.0.join("seiri/active").join(&id).join("skills/skill"),
            f.0.join("agents-root/skills/skill"),
        )
        .unwrap();
        if phase == "completed" || phase == "both" {
            fs::write(record.join("completed"), b"1").unwrap();
        }
        if phase == "released" {
            fs::write(record.join(RELEASED), b"1").unwrap();
        }
        if phase == "rolled-back" || phase == "both" {
            fs::write(record.join("rolled-back"), b"1").unwrap();
        }
        let temporary =
            f.0.join("codex")
                .join(format!(".seiri-codex-{}.tmp", pending.id));
        fs::write(&temporary, b"temporary").unwrap();
        let pointer = f.bytes("seiri/activation-pending.json");
        if phase == "both" {
            assert!(store.pending_link_recovery_blocked().is_err());
        } else {
            assert_eq!(
                store.pending_link_recovery_blocked().unwrap(),
                phase != "completed"
            );
        }
        if phase == "pending" {
            f.file(
                "seiri/profiles/demo.toml",
                "name='demo'\nscope='global'\ntargets=['codex']\n",
            );
            let roots = CodexProfileRoots::capture(
                &f.0.join("seiri"),
                &f.0.join("codex"),
                &f.0.join("agents-root"),
                &f.0.join("claude"),
                &f.0.join("home"),
            )
            .unwrap();
            let preview = crate::activation_apply::prepare_codex_with_vault(
                &crate::profile_store::ProfileStore::new(f.0.join("seiri")),
                roots,
                "demo",
                crate::activation_apply::SkillMode::Copy,
                vault.clone(),
            );
            assert!(preview.view.recovery_required);
            assert!(preview.plan.is_none());
            assert!(preview
                .view
                .blockers
                .iter()
                .any(|message| message.contains("skill link change")));
        }
        *vault.0.lock().unwrap() = None;
        assert_eq!(
            store.release_codex_pending(true),
            Err(if phase == "both" {
                TransactionError::RecoveryRequired
            } else {
                TransactionError::SkillLinkRecovery
            }),
            "{phase}"
        );
        assert_eq!(fs::read(&temporary).unwrap(), b"temporary");
        assert_eq!(f.bytes("seiri/activation-pending.json"), pointer);
        assert_eq!(f.bytes("codex/AGENTS.md"), id.as_bytes());
        assert_eq!(f.bytes("codex/config.toml"), b"after");
        assert!(fs::symlink_metadata(f.0.join("agents-root/skills/skill"))
            .unwrap()
            .file_type()
            .is_symlink());
        *vault.0.lock().unwrap() = Some([9; 32]);
        if phase == "completed" {
            assert_eq!(
                store.recover().err(),
                Some(TransactionError::RecoveryRequired)
            );
            assert_eq!(fs::read(&temporary).unwrap(), b"temporary");
            assert_eq!(f.bytes("seiri/activation-pending.json"), pointer);
            fs::remove_file(&temporary).unwrap();
            std::os::unix::fs::symlink(f.0.join("codex/AGENTS.md"), &temporary).unwrap();
            assert_eq!(
                store.recover().err(),
                Some(TransactionError::RecoveryRequired)
            );
            assert!(fs::symlink_metadata(&temporary)
                .unwrap()
                .file_type()
                .is_symlink());
            assert_eq!(f.bytes("seiri/activation-pending.json"), pointer);
            fs::remove_file(&temporary).unwrap();
            fs::rename(f.0.join("codex"), f.0.join("codex-original")).unwrap();
            fs::create_dir(f.0.join("codex")).unwrap();
            assert_eq!(
                store.recover().err(),
                Some(TransactionError::RecoveryRequired)
            );
            assert_eq!(f.bytes("seiri/activation-pending.json"), pointer);
            fs::remove_dir(f.0.join("codex")).unwrap();
            fs::rename(f.0.join("codex-original"), f.0.join("codex")).unwrap();
            assert!(matches!(store.recover().unwrap(), Recovery::Completed(_)));
            assert!(matches!(store.recover().unwrap(), Recovery::NothingPending));
            assert_eq!(f.bytes("codex/AGENTS.md"), id.as_bytes());
        } else {
            fs::remove_file(&temporary).unwrap();
            let expected = if phase == "both" {
                TransactionError::RecoveryRequired
            } else {
                TransactionError::SkillLinkRecovery
            };
            assert_eq!(store.recover().err(), Some(expected));
            assert_eq!(f.bytes("seiri/activation-pending.json"), pointer);
        }
    }
}

#[test]
fn interrupted_profile_transaction_recovers_all_targets() {
    let f = Fixture::new();
    for name in ["codex", "agents-root", "claude", "home"] {
        fs::create_dir_all(f.0.join(name)).unwrap();
    }
    f.file("codex/config.toml", "before");
    f.file("codex/AGENTS.md", "old");
    let roots = CodexProfileRoots::capture(
        &f.0.join("seiri"),
        &f.0.join("codex"),
        &f.0.join("agents-root"),
        &f.0.join("claude"),
        &f.0.join("home"),
    )
    .unwrap();
    let vault = Arc::new(KeyVault::default());
    let store = FileTransactions::open_codex_profile_with_keys(roots, vault.clone()).unwrap();
    assert!(catch_unwind(AssertUnwindSafe(|| {
        let _ = store.apply_with(
            vec![
                change(Some(b"before"), Some(b"after")),
                FileChange {
                    target: TargetFile::CodexInstructions,
                    expected: Some(b"old".to_vec()),
                    replacement: Some(b"new".to_vec()),
                },
                FileChange {
                    target: TargetFile::CodexState,
                    expected: None,
                    replacement: Some(b"state".to_vec()),
                },
            ],
            |index| {
                if index == 2 {
                    panic!("synthetic interruption");
                }
                Ok(())
            },
        );
    }))
    .is_err());
    let capture = || {
        CodexProfileRoots::capture(
            &f.0.join("seiri"),
            &f.0.join("codex"),
            &f.0.join("agents-root"),
            &f.0.join("claude"),
            &f.0.join("home"),
        )
        .unwrap()
    };
    assert!(
        crate::activation_apply::recover_codex_with_vault(capture(), false, vault.clone()).is_err()
    );
    assert_eq!(f.bytes("codex/config.toml"), b"after");
    crate::activation_apply::recover_codex_with_vault(capture(), true, vault).unwrap();
    assert_eq!(f.bytes("codex/config.toml"), b"before");
    assert_eq!(f.bytes("codex/AGENTS.md"), b"old");
    assert!(!f.0.join("seiri/codex-activation-state.json").exists());
}

#[test]
fn coordinated_release_clears_codex_ownership_even_if_home_moved() {
    let f = Fixture::new();
    for name in ["codex", "agents-root", "claude", "home"] {
        fs::create_dir_all(f.0.join(name)).unwrap();
    }
    let roots = CodexProfileRoots::capture(
        &f.0.join("seiri"),
        &f.0.join("codex"),
        &f.0.join("agents-root"),
        &f.0.join("claude"),
        &f.0.join("home"),
    )
    .unwrap();
    let vault = Arc::new(KeyVault::default());
    let store = FileTransactions::open_codex_profile_with_keys(roots, vault.clone()).unwrap();
    let id = unique_id();
    let state = serde_json::to_vec(&serde_json::json!({
        "version": 1, "agent": "codex", "profile": "profile", "transaction": id,
        "codex_identity": store.scope_identity().unwrap(), "skill_root": store.skill_root_binding().unwrap(),
        "files": [], "mcp": { "block": {"record": id, "index": 0}, "offset": 0, "length": 1, "names": ["server"], "original_absent": true }
    })).unwrap();
    store
        .apply_named(
            id,
            vec![
                change(None, Some(b"config")),
                FileChange {
                    target: TargetFile::CodexState,
                    expected: None,
                    replacement: Some(state),
                },
            ],
        )
        .unwrap();
    assert!(crate::activation_apply::release_mcp_coordinated_with_vault(
        &f.0.join("seiri"),
        &f.0.join("claude"),
        &f.0.join("codex"),
        &f.0.join("agents-root"),
        &f.0.join("home"),
        true,
        vault.clone()
    )
    .is_err());
    *vault.0.lock().unwrap() = None;
    fs::rename(f.0.join("codex"), f.0.join("moved-codex")).unwrap();
    crate::activation_apply::release_mcp_coordinated_with_vault(
        &f.0.join("seiri"),
        &f.0.join("claude"),
        &f.0.join("codex"),
        &f.0.join("agents-root"),
        &f.0.join("home"),
        true,
        vault.clone(),
    )
    .unwrap();
    let released: serde_json::Value =
        serde_json::from_slice(&f.bytes("seiri/codex-activation-state.json")).unwrap();
    assert!(released["mcp"].is_null());
    assert_eq!(f.bytes("moved-codex/config.toml"), b"config");
    assert!(!f.0.join("seiri/backup-key-in-use").exists());
    crate::activation_apply::release_mcp_coordinated_with_vault(
        &f.0.join("seiri"),
        &f.0.join("claude"),
        &f.0.join("codex"),
        &f.0.join("agents-root"),
        &f.0.join("home"),
        true,
        vault,
    )
    .unwrap();
}

#[test]
fn release_paths_reject_reserved_antigravity_state_and_keep_marker() {
    let f = Fixture::new();
    for name in ["codex", "agents-root", "claude", "home"] {
        fs::create_dir_all(f.0.join(name)).unwrap();
    }
    f.file("seiri/backup-key-in-use", "1");
    f.file("seiri/antigravity-activation-state.json", "unknown");
    let vault = Arc::new(KeyVault::default());
    assert!(crate::activation_apply::release_mcp_with_vault(
        &f.0.join("seiri"),
        &f.0.join("claude"),
        true,
        vault.clone()
    )
    .is_err());
    assert!(crate::activation_apply::release_mcp_coordinated_with_vault(
        &f.0.join("seiri"),
        &f.0.join("claude"),
        &f.0.join("codex"),
        &f.0.join("agents-root"),
        &f.0.join("home"),
        true,
        vault
    )
    .is_err());
    let codex = FileTransactions::open_codex_with_keys(
        &f.0.join("seiri"),
        &f.0.join("codex"),
        Arc::new(KeyVault::default()),
    )
    .unwrap();
    assert!(codex.release_codex_pending(true).is_err());
    assert_eq!(f.bytes("seiri/backup-key-in-use"), b"1");
    assert_eq!(
        f.bytes("seiri/antigravity-activation-state.json"),
        b"unknown"
    );
}

#[test]
#[cfg(unix)]
fn release_rejects_dangling_reserved_antigravity_state_link() {
    use std::os::unix::fs::symlink;

    let f = Fixture::new();
    f.file("seiri/backup-key-in-use", "1");
    symlink(
        "missing",
        f.0.join("seiri/antigravity-activation-state.json"),
    )
    .unwrap();
    assert!(crate::activation_apply::release_mcp_with_vault(
        &f.0.join("seiri"),
        &f.0.join("claude"),
        true,
        Arc::new(KeyVault::default()),
    )
    .is_err());
    assert_eq!(f.bytes("seiri/backup-key-in-use"), b"1");
}

#[test]
fn coordinated_release_rejects_unverified_codex_state_and_keeps_key_marker() {
    let f = Fixture::new();
    for name in ["codex", "agents-root", "claude", "home"] {
        fs::create_dir_all(f.0.join(name)).unwrap();
    }
    f.file("seiri/backup-key-in-use", "1");
    f.file("seiri/codex-activation-state.json", "{}");
    f.file("codex/config.toml", "unchanged");
    let result = crate::activation_apply::release_mcp_coordinated_with_vault(
        &f.0.join("seiri"),
        &f.0.join("claude"),
        &f.0.join("codex"),
        &f.0.join("agents-root"),
        &f.0.join("home"),
        true,
        Arc::new(KeyVault::default()),
    );
    assert!(result.is_err());
    assert_eq!(f.bytes("seiri/backup-key-in-use"), b"1");
    assert_eq!(f.bytes("seiri/codex-activation-state.json"), b"{}");
    assert_eq!(f.bytes("codex/config.toml"), b"unchanged");
}

#[test]
#[cfg(unix)]
fn skill_copy_uses_verified_directory_handle_after_path_swap() {
    let f = Fixture::new();
    for name in ["codex", "agents-root/skills", "claude", "home", "outside"] {
        fs::create_dir_all(f.0.join(name)).unwrap();
    }
    let roots = CodexProfileRoots::capture(
        &f.0.join("seiri"),
        &f.0.join("codex"),
        &f.0.join("agents-root"),
        &f.0.join("claude"),
        &f.0.join("home"),
    )
    .unwrap();
    let store =
        FileTransactions::open_codex_profile_with_keys(roots, Arc::new(KeyVault::default()))
            .unwrap();
    let target = TargetFile::CodexSkill {
        name: "demo".into(),
        components: vec!["SKILL.md".into()],
    };
    let (root, relative) = store.codex_location(&target).unwrap().unwrap();
    fs::rename(
        f.0.join("agents-root/skills"),
        f.0.join("agents-root/old-skills"),
    )
    .unwrap();
    std::os::unix::fs::symlink(f.0.join("outside"), f.0.join("agents-root/skills")).unwrap();
    assert!(store.codex_location(&target).is_err());
    let parent = child(&root, "demo", true).unwrap();
    publish(&parent, "SKILL.md", b"safe").unwrap();
    assert_eq!(f.bytes("agents-root/old-skills/demo/SKILL.md"), b"safe");
    assert!(!f.0.join("outside/demo").exists());
    assert_eq!(relative, Path::new("demo/SKILL.md"));
}

#[test]
fn interrupted_state_only_release_is_rolled_back() {
    let f = Fixture::new();
    for name in ["codex", "agents-root", "claude", "home"] {
        fs::create_dir_all(f.0.join(name)).unwrap();
    }
    f.file("seiri/codex-activation-state.json", "before");
    let roots = CodexProfileRoots::capture(
        &f.0.join("seiri"),
        &f.0.join("codex"),
        &f.0.join("agents-root"),
        &f.0.join("claude"),
        &f.0.join("home"),
    )
    .unwrap();
    let store =
        FileTransactions::open_codex_profile_with_keys(roots, Arc::new(KeyVault::default()))
            .unwrap();
    assert!(catch_unwind(AssertUnwindSafe(|| {
        let _lock = store.lock().unwrap();
        let _ = store.apply_locked(
            unique_id(),
            vec![FileChange {
                target: TargetFile::CodexState,
                expected: Some(b"before".to_vec()),
                replacement: Some(b"after".to_vec()),
            }],
            true,
            |_| panic!("synthetic interruption"),
        );
    }))
    .is_err());
    assert!(matches!(store.recover().unwrap(), Recovery::RolledBack(_)));
    assert_eq!(f.bytes("seiri/codex-activation-state.json"), b"before");
}

#[test]
fn completed_archive_can_be_read_after_skills_directory_is_created() {
    let f = Fixture::new();
    for name in ["codex", "agents-root", "claude", "home"] {
        fs::create_dir_all(f.0.join(name)).unwrap();
    }
    let roots = CodexProfileRoots::capture(
        &f.0.join("seiri"),
        &f.0.join("codex"),
        &f.0.join("agents-root"),
        &f.0.join("claude"),
        &f.0.join("home"),
    )
    .unwrap();
    let vault = Arc::new(KeyVault::default());
    let before = FileTransactions::open_codex_profile_with_keys(roots, vault).unwrap();
    let record = before
        .apply(vec![FileChange {
            target: TargetFile::CodexInstructions,
            expected: None,
            replacement: Some(b"before".to_vec()),
        }])
        .unwrap();
    let after = before.create_codex_skills(None).unwrap();
    assert_eq!(
        after
            .committed_archive(&record.id)
            .unwrap()
            .side(0, false, &TargetFile::CodexInstructions)
            .unwrap(),
        Some(b"before".to_vec())
    );
    assert!(after.undo(&record.id).is_err());
    fs::rename(
        f.0.join("agents-root/skills"),
        f.0.join("agents-root/old-skills"),
    )
    .unwrap();
    fs::create_dir(f.0.join("agents-root/skills")).unwrap();
    assert!(after.committed_archive(&record.id).is_err());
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
