//! Codex profile fixtures; no real agent configuration or keyring access.
use seiri_core::{
    activation_apply::{
        prepare_codex_with_vault, release_codex_mcp_with_vault, undo_codex_with_vault,
        ActivationError, PlanCache, SkillMode,
    },
    backup_crypto::{BackupKeyError, BackupKeys},
    file_transactions::CodexProfileRoots,
    mcp::{
        McpLibrary, SecretCleanupError, SecretReadError, SecretReader, SecretStore,
        SecretWriteError,
    },
    profile_store::ProfileStore,
};
use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
};
use zeroize::Zeroizing;

#[derive(Default)]
struct Vault {
    key: Mutex<Option<[u8; 32]>>,
    secrets: Mutex<BTreeMap<String, Vec<u8>>>,
}
impl SecretReader for Vault {
    fn read(&self, id: &str) -> Result<Zeroizing<Vec<u8>>, SecretReadError> {
        self.secrets
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .map(Zeroizing::new)
            .ok_or(SecretReadError)
    }
}
impl SecretStore for &Vault {
    fn put_new(&mut self, id: &str, bytes: &[u8]) -> Result<(), SecretWriteError> {
        self.secrets
            .lock()
            .unwrap()
            .insert(id.into(), bytes.to_vec());
        Ok(())
    }
    fn delete(&mut self, id: &str) -> Result<(), SecretCleanupError> {
        self.secrets.lock().unwrap().remove(id);
        Ok(())
    }
}
impl BackupKeys for Vault {
    fn backup_key(&self, create: bool) -> Result<Zeroizing<[u8; 32]>, BackupKeyError> {
        let mut key = self.key.lock().unwrap();
        if create && key.is_none() {
            *key = Some([3; 32]);
        }
        key.map(Zeroizing::new).ok_or(BackupKeyError)
    }
}

#[test]
fn codex_preview_tokens_are_single_use_and_invalidated_by_replanning() {
    let f = Fixture::new();
    f.profile("a", "");
    let prepare =
        || prepare_codex_with_vault(&f.store(), f.roots(), "a", SkillMode::Copy, f.vault.clone());
    let mut cache = PlanCache::default();
    let first = cache.replace_codex(prepare()).unwrap().token.unwrap();
    assert!(cache.take_codex(&first).is_ok());
    assert!(cache.take_codex(&first).is_err());
    let token = cache.replace_codex(prepare()).unwrap().token.unwrap();
    assert!(cache.take_codex("wrong-token").is_err());
    assert!(cache.take_codex(&token).is_err());
    let old = cache.replace_codex(prepare()).unwrap().token.unwrap();
    let new = cache.replace_codex(prepare()).unwrap().token.unwrap();
    assert_ne!(old, new);
    assert!(cache.take_codex(&old).is_err());
    assert!(cache.take_codex(&new).is_err());
    let token = cache.replace_codex(prepare()).unwrap().token.unwrap();
    cache.invalidate();
    assert!(cache.take_codex(&token).is_err());
}

#[test]
fn cached_codex_plan_rejects_replaced_root_before_any_write() {
    let f = Fixture::new();
    f.profile("a", "instructions='one'");
    f.file("seiri/library/instructions/one.md", "managed");
    let draft =
        prepare_codex_with_vault(&f.store(), f.roots(), "a", SkillMode::Copy, f.vault.clone());
    let mut cache = PlanCache::default();
    let token = cache.replace_codex(draft).unwrap().token.unwrap();
    // Windows refuses to rename a folder while the cached plan holds a handle to it,
    // which already blocks the replacement; only other systems can test the swap.
    if cfg!(windows) {
        assert!(fs::rename(f.root.join("codex"), f.root.join("old-codex")).is_err());
        return;
    }
    fs::rename(f.root.join("codex"), f.root.join("old-codex")).unwrap();
    fs::create_dir(f.root.join("codex")).unwrap();
    assert!(cache
        .take_codex(&token)
        .unwrap()
        .apply(&f.store(), true)
        .is_err());
    assert!(!f.root.join("codex/AGENTS.md").exists());
    assert!(!f.root.join("old-codex/AGENTS.md").exists());
    assert!(cache.take_codex(&token).is_err());
}

#[test]
fn mcp_undo_preserves_foreign_changes_and_follows_the_undo_chain() {
    let f = Fixture::new();
    f.file(
        "home/.claude.json",
        r#"{"mcpServers":{"alpha":{"command":"one"},"beta":{"command":"two"}}}"#,
    );
    McpLibrary::new(f.root.join("seiri"))
        .import_claude(&f.root.join("home"), &mut f.vault.as_ref())
        .unwrap();
    f.profile("a", "mcp=['alpha']");
    f.profile("b", "mcp=['beta']");
    f.file("codex/config.toml", "model = 'old'\n");
    let a = f.apply("a");
    let b = f.apply("b");
    let config = f.root.join("codex/config.toml");
    let current = fs::read_to_string(&config).unwrap();
    fs::write(&config, format!("{current}\n# foreign change\n")).unwrap();
    undo_codex_with_vault(f.roots(), &b, true, f.vault.clone()).unwrap();
    let after = fs::read_to_string(&config).unwrap();
    assert!(after.contains("# foreign change"));
    assert!(after.contains("[mcp_servers.alpha]"));
    assert!(!after.contains("[mcp_servers.beta]"));
    undo_codex_with_vault(f.roots(), &a, true, f.vault.clone()).unwrap();
    let after = fs::read_to_string(&config).unwrap();
    assert!(after.contains("# foreign change"));
    assert!(!after.contains("mcp_servers"));
}

#[test]
fn conflicting_or_edited_mcp_block_is_reported_and_never_changed() {
    let f = Fixture::new();
    f.file(
        "home/.claude.json",
        r#"{"mcpServers":{"alpha":{"command":"one"}}}"#,
    );
    McpLibrary::new(f.root.join("seiri"))
        .import_claude(&f.root.join("home"), &mut f.vault.as_ref())
        .unwrap();
    f.profile("a", "mcp=['alpha']");
    f.file(
        "codex/config.toml",
        "[mcp_servers.alpha]\ncommand = 'foreign'\n",
    );
    let draft =
        prepare_codex_with_vault(&f.store(), f.roots(), "a", SkillMode::Copy, f.vault.clone());
    assert!(draft.plan.is_none());
    assert!(!draft.view.mcp_drift_release);
    assert!(draft
        .view
        .blockers
        .iter()
        .any(|message| message.contains("alpha")));
    f.file("codex/config.toml", "model = 'fixture'\n");
    let id = f.apply("a");
    let config = f.root.join("codex/config.toml");
    let original = fs::read(&config).unwrap();
    let mut unsupported = original.clone();
    unsupported.extend_from_slice(b"\n\xff");
    fs::write(&config, unsupported).unwrap();
    let draft =
        prepare_codex_with_vault(&f.store(), f.roots(), "a", SkillMode::Copy, f.vault.clone());
    assert!(draft.plan.is_none());
    assert!(!draft.view.mcp_drift_release);
    fs::write(&config, original).unwrap();
    let edited = fs::read_to_string(&config)
        .unwrap()
        .replace("command = \"one\"", "command = \"changed\"");
    fs::write(&config, &edited).unwrap();
    let draft =
        prepare_codex_with_vault(&f.store(), f.roots(), "a", SkillMode::Copy, f.vault.clone());
    assert!(draft.plan.is_none());
    assert!(draft.view.mcp_drift_release);
    assert!(!draft.view.mcp_release);
    assert!(draft
        .view
        .blockers
        .iter()
        .any(|message| message.contains("alpha")));
    assert!(undo_codex_with_vault(f.roots(), &id, true, f.vault.clone()).is_err());
    assert!(release_codex_mcp_with_vault(f.roots(), false, f.vault.clone()).is_err());
    release_codex_mcp_with_vault(f.roots(), true, f.vault.clone()).unwrap();
    release_codex_mcp_with_vault(f.roots(), true, f.vault.clone()).unwrap();
    assert_eq!(fs::read_to_string(config).unwrap(), edited);
    let draft =
        prepare_codex_with_vault(&f.store(), f.roots(), "a", SkillMode::Copy, f.vault.clone());
    assert!(draft.plan.is_none());
    assert!(draft
        .view
        .blockers
        .iter()
        .any(|message| message.contains("alpha")));
    undo_codex_with_vault(f.roots(), &id, true, f.vault.clone()).unwrap();
    assert_eq!(
        fs::read_to_string(f.root.join("codex/config.toml")).unwrap(),
        edited
    );
}

#[test]
fn lost_backup_key_offers_coordinated_release_in_preview() {
    let f = Fixture::new();
    f.file(
        "home/.claude.json",
        r#"{"mcpServers":{"alpha":{"command":"one"}}}"#,
    );
    McpLibrary::new(f.root.join("seiri"))
        .import_claude(&f.root.join("home"), &mut f.vault.as_ref())
        .unwrap();
    f.profile("a", "mcp=['alpha']");
    f.apply("a");
    *f.vault.key.lock().unwrap() = None;
    let draft =
        prepare_codex_with_vault(&f.store(), f.roots(), "a", SkillMode::Copy, f.vault.clone());
    assert!(draft.plan.is_none());
    assert!(draft.view.mcp_release);
    assert!(!draft.view.mcp_drift_release);
}

#[test]
fn explicit_link_mode_copies_skills_and_undo_removes_files() {
    let f = Fixture::new();
    f.profile("a", "skills=['sample']");
    f.file("seiri/library/skills/sample/SKILL.md", "one");
    let draft =
        prepare_codex_with_vault(&f.store(), f.roots(), "a", SkillMode::Link, f.vault.clone());
    assert!(draft.view.blockers.is_empty(), "{:?}", draft.view.blockers);
    let id = draft.plan.unwrap().apply(&f.store(), true).unwrap().id;
    let skill = f.root.join("agents/skills/sample");
    assert!(!fs::symlink_metadata(&skill)
        .unwrap()
        .file_type()
        .is_symlink());
    f.file("seiri/library/skills/sample/SKILL.md", "two");
    assert_eq!(fs::read(skill.join("SKILL.md")).unwrap(), b"one");
    undo_codex_with_vault(f.roots(), &id, true, f.vault.clone()).unwrap();
    assert!(!skill.join("SKILL.md").exists());
}

#[cfg(unix)]
#[test]
fn preview_plans_changes_to_a_managed_link_without_touching_it() {
    let f = Fixture::new();
    f.profile("a", "skills=['sample']");
    f.profile("empty", "");
    f.file("seiri/library/skills/sample/SKILL.md", "one");
    let id = f.apply("a");
    let record = f.root.join("seiri/backups").join(&id).join("activation");
    let state_path = f.root.join("seiri/codex-activation-state.json");
    let mut state: serde_json::Value =
        serde_json::from_slice(&fs::read(&state_path).unwrap()).unwrap();
    let index = state["files"][0]["current"]["index"].as_u64().unwrap() as usize;
    state["files"][0]["target"] = serde_json::json!({"kind":"codexSkillLink", "name":"sample"});
    let encoded = serde_json::to_vec(&state).unwrap();
    let manifest_path = record.join("manifest.json");
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    let state_index = manifest["entries"]
        .as_array()
        .unwrap()
        .iter()
        .position(|entry| entry["target"]["kind"] == "codexState")
        .unwrap();
    manifest["entries"][index]["target"] =
        serde_json::json!({"kind":"codexSkillLink", "name":"sample"});
    manifest["entries"][index]["after"] = serde_json::json!(id.len());
    manifest["entries"][state_index]["after"] = serde_json::json!(encoded.len());
    fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    fs::write(
        record.join("after").join(format!("{index}.bin")),
        id.as_bytes(),
    )
    .unwrap();
    fs::write(
        record.join("after").join(format!("{state_index}.bin")),
        &encoded,
    )
    .unwrap();
    fs::write(&state_path, encoded).unwrap();
    let skill = f.root.join("agents/skills/sample");
    let snapshot = f.root.join("seiri/active").join(&id).join("skills/sample");
    fs::create_dir_all(&snapshot).unwrap();
    fs::copy(skill.join("SKILL.md"), snapshot.join("SKILL.md")).unwrap();
    fs::remove_dir_all(&skill).unwrap();
    std::os::unix::fs::symlink(&snapshot, &skill).unwrap();
    let preview = |name| {
        prepare_codex_with_vault(
            &f.store(),
            f.roots(),
            name,
            SkillMode::Copy,
            f.vault.clone(),
        )
    };
    let unchanged = preview("a");
    assert!(
        unchanged.view.blockers.is_empty(),
        "{:?}",
        unchanged.view.blockers
    );
    assert!(unchanged.plan.is_some());
    let removed = preview("empty");
    assert!(
        removed.view.blockers.is_empty(),
        "{:?}",
        removed.view.blockers
    );
    assert!(removed.plan.is_some());
    f.file("seiri/library/skills/sample/SKILL.md", "two");
    let replaced = preview("a");
    assert!(replaced
        .view
        .blockers
        .iter()
        .all(|message| !message.contains("temporarily unavailable")));
    // A preview never changes the link.
    assert_eq!(fs::read_link(&skill).unwrap(), snapshot);
}
struct Fixture {
    root: PathBuf,
    vault: Arc<Vault>,
}
impl Fixture {
    fn new() -> Self {
        static ID: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "seiri-codex-profile-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        for path in ["seiri", "codex", "agents", "claude", "home"] {
            fs::create_dir_all(root.join(path)).unwrap();
        }
        Self {
            root,
            vault: Arc::default(),
        }
    }
    fn file(&self, path: &str, bytes: &str) {
        let path = self.root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    fn profile(&self, name: &str, fields: &str) {
        self.file(
            &format!("seiri/profiles/{name}.toml"),
            &format!("name='{name}'\nscope='global'\ntargets=['codex']\n{fields}"),
        );
    }
    fn roots(&self) -> CodexProfileRoots {
        CodexProfileRoots::capture(
            &self.root.join("seiri"),
            &self.root.join("codex"),
            &self.root.join("agents"),
            &self.root.join("claude"),
            &self.root.join("home"),
        )
        .unwrap()
    }
    fn store(&self) -> ProfileStore {
        ProfileStore::new(self.root.join("seiri"))
    }
    fn apply(&self, name: &str) -> String {
        let draft = prepare_codex_with_vault(
            &self.store(),
            self.roots(),
            name,
            SkillMode::Copy,
            self.vault.clone(),
        );
        assert!(draft.view.blockers.is_empty(), "{:?}", draft.view.blockers);
        draft.plan.unwrap().apply(&self.store(), true).unwrap().id
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

#[test]
fn instruction_sections_filter_restore_and_block_invalid_or_foreign_markers() {
    let f = Fixture::new();
    f.profile("a", "instructions='first'");
    f.profile("b", "instructions='second'");
    f.file("seiri/library/instructions/first.md", "common\r\n<!-- seiri:agent=claude -->\nClaude\n<!-- /seiri -->\n<!-- seiri:agent=codex -->\nCodex\n<!-- /seiri -->\nend");
    f.file("seiri/library/instructions/second.md", "other");
    f.file("codex/AGENTS.md", "foreign");
    f.apply("a");
    assert_eq!(
        fs::read(f.root.join("codex/AGENTS.md")).unwrap(),
        b"common\r\nCodex\nend"
    );
    f.apply("b");
    f.apply("a");
    assert_eq!(
        fs::read(f.root.join("codex/AGENTS.md")).unwrap(),
        b"common\r\nCodex\nend"
    );
    f.file(
        "seiri/library/instructions/second.md",
        "<!-- seiri :agent=claude -->\nunsafe",
    );
    let draft =
        prepare_codex_with_vault(&f.store(), f.roots(), "b", SkillMode::Copy, f.vault.clone());
    assert!(!draft.view.blockers.is_empty());
    assert!(draft.plan.is_none());
    assert_eq!(
        fs::read(f.root.join("codex/AGENTS.md")).unwrap(),
        b"common\r\nCodex\nend"
    );

    let other = Fixture::new();
    other.profile("a", "instructions='first'");
    other.file("seiri/library/instructions/first.md", "safe");
    for foreign in [
        b"<!-- seiri:agent=claude -->".as_slice(),
        b"<!-- /seiri -->",
        b"<!-- seiri :agent=claude -->",
        b"prefix <!--\t/\tseiri -->",
        b"\xff",
    ] {
        fs::write(other.root.join("codex/AGENTS.md"), foreign).unwrap();
        let draft = prepare_codex_with_vault(
            &other.store(),
            other.roots(),
            "a",
            SkillMode::Copy,
            other.vault.clone(),
        );
        assert!(!draft.view.blockers.is_empty());
        assert!(draft.plan.is_none());
        assert_eq!(
            fs::read(other.root.join("codex/AGENTS.md")).unwrap(),
            foreign
        );
    }
}

#[test]
fn rendered_instructions_are_byte_exact_and_undo_returns_to_the_baseline() {
    let f = Fixture::new();
    f.profile("a", "instructions='first'");
    f.profile("b", "instructions='plain'");
    let marked = "é common\r\n<!-- seiri:agent=claude -->\nC\n<!-- /seiri -->\n<!-- seiri:agent=codex -->\nX1\r\n<!-- /seiri -->\n<!-- seiri:agent=antigravity -->\nG\n<!-- /seiri -->\n<!-- seiri:agent=codex -->\nX2\n<!-- /seiri -->\ntail\r\nno final newline";
    let plain = "終 plain\r\nmixed\nno final newline";
    f.file("seiri/library/instructions/first.md", marked);
    f.file("seiri/library/instructions/plain.md", plain);
    f.file("codex/AGENTS.md", "foreign\r\n");
    let read = || fs::read(f.root.join("codex/AGENTS.md")).unwrap();
    let a = f.apply("a");
    let rendered = "é common\r\nX1\r\nX2\ntail\r\nno final newline".as_bytes();
    assert_eq!(read(), rendered);
    let b = f.apply("b");
    assert_eq!(read(), plain.as_bytes());
    let again = f.apply("a");
    assert_eq!(read(), rendered);
    undo_codex_with_vault(f.roots(), &again, true, f.vault.clone()).unwrap();
    assert_eq!(read(), plain.as_bytes());
    undo_codex_with_vault(f.roots(), &b, true, f.vault.clone()).unwrap();
    assert_eq!(read(), rendered);
    undo_codex_with_vault(f.roots(), &a, true, f.vault.clone()).unwrap();
    assert_eq!(read(), b"foreign\r\n");
}

#[test]
fn invalid_markers_block_with_a_clear_message_and_change_nothing() {
    let f = Fixture::new();
    f.profile("a", "instructions='first'");
    f.file("codex/AGENTS.md", "foreign");
    for source in [
        "<!-- seiri:agent=codex -->\nunclosed",
        "<!-- seiri:agent=other -->\nx\n<!-- /seiri -->",
        "<!-- /seiri -->",
        "<!-- seiri :agent=codex -->\nx\n<!-- /seiri -->",
        "a\rb",
    ] {
        f.file("seiri/library/instructions/first.md", source);
        let draft =
            prepare_codex_with_vault(&f.store(), f.roots(), "a", SkillMode::Copy, f.vault.clone());
        assert!(draft.plan.is_none(), "{source:?}");
        assert!(
            draft
                .view
                .blockers
                .contains(&ActivationError::InstructionSections.to_string()),
            "{source:?}: {:?}",
            draft.view.blockers
        );
        assert_eq!(
            fs::read(f.root.join("codex/AGENTS.md")).unwrap(),
            b"foreign"
        );
    }
}

#[test]
fn switches_from_instructions_to_skills_and_restores_the_baseline() {
    let f = Fixture::new();
    f.profile("a", "instructions='one'");
    f.profile("b", "skills=['sample']");
    f.file("seiri/library/instructions/one.md", "managed");
    f.file("seiri/library/skills/sample/SKILL.md", "skill");
    f.file("codex/AGENTS.md", "original");
    let a = f.apply("a");
    assert_eq!(
        fs::read(f.root.join("codex/AGENTS.md")).unwrap(),
        b"managed"
    );
    let b = f.apply("b");
    assert_eq!(
        fs::read(f.root.join("codex/AGENTS.md")).unwrap(),
        b"original"
    );
    assert_eq!(
        fs::read(f.root.join("agents/skills/sample/SKILL.md")).unwrap(),
        b"skill"
    );
    undo_codex_with_vault(f.roots(), &b, true, f.vault.clone()).unwrap();
    assert_eq!(
        fs::read(f.root.join("codex/AGENTS.md")).unwrap(),
        b"managed"
    );
    assert!(!f.root.join("agents/skills/sample/SKILL.md").exists());
    assert!(f.root.join("agents/skills").is_dir());
    undo_codex_with_vault(f.roots(), &a, true, f.vault.clone()).unwrap();
    assert_eq!(
        fs::read(f.root.join("codex/AGENTS.md")).unwrap(),
        b"original"
    );
}

#[test]
fn instruction_override_and_large_content_are_preview_warnings() {
    let f = Fixture::new();
    f.profile("a", "instructions='one'");
    f.file("seiri/library/instructions/one.md", &"x".repeat(32_769));
    f.file("codex/AGENTS.override.md", "foreign");
    let draft =
        prepare_codex_with_vault(&f.store(), f.roots(), "a", SkillMode::Copy, f.vault.clone());
    assert!(draft.plan.is_some(), "{:?}", draft.view.blockers);
    assert!(draft
        .view
        .shadowing
        .iter()
        .any(|warning| warning.contains("AGENTS.override.md")));
    assert!(draft
        .view
        .shadowing
        .iter()
        .any(|warning| warning.contains("32,768")));
    assert_eq!(
        fs::read(f.root.join("codex/AGENTS.override.md")).unwrap(),
        b"foreign"
    );
}

#[test]
fn foreign_skill_and_stale_instruction_block_without_overwriting() {
    let f = Fixture::new();
    f.profile("skill", "skills=['sample']");
    f.file("seiri/library/skills/sample/SKILL.md", "managed");
    f.file("agents/skills/sample/SKILL.md", "foreign");
    let draft = prepare_codex_with_vault(
        &f.store(),
        f.roots(),
        "skill",
        SkillMode::Copy,
        f.vault.clone(),
    );
    assert!(draft.plan.is_none());
    assert_eq!(
        fs::read(f.root.join("agents/skills/sample/SKILL.md")).unwrap(),
        b"foreign"
    );

    f.profile("instruction", "instructions='one'");
    f.file("seiri/library/instructions/one.md", "managed");
    f.apply("instruction");
    f.file("codex/AGENTS.md", "outside edit");
    let draft = prepare_codex_with_vault(
        &f.store(),
        f.roots(),
        "instruction",
        SkillMode::Copy,
        f.vault.clone(),
    );
    assert!(draft.plan.is_none());
    assert_eq!(
        fs::read(f.root.join("codex/AGENTS.md")).unwrap(),
        b"outside edit"
    );
}

#[test]
fn codex_copy_skill_switch_and_undo_reapply() {
    let f = Fixture::new();
    f.profile("a", "skills=['alpha']");
    f.profile("b", "skills=['beta']");
    f.file("seiri/library/skills/alpha/SKILL.md", "# Alpha");
    f.file("seiri/library/skills/alpha/support.txt", "support");
    f.file("seiri/library/skills/beta/SKILL.md", "# Beta");
    let read = || {
        [
            fs::read(f.root.join("agents/skills/alpha/SKILL.md")).unwrap(),
            fs::read(f.root.join("agents/skills/alpha/support.txt")).unwrap(),
        ]
    };
    f.apply("a");
    let before = read();
    f.apply("b");
    f.apply("a");
    assert_eq!(before, read());
    let g = Fixture::new();
    g.profile("a", "skills=['alpha']");
    g.file("seiri/library/skills/alpha/SKILL.md", "# Alpha");
    let id = g.apply("a");
    undo_codex_with_vault(g.roots(), &id, true, g.vault.clone()).unwrap();
    g.apply("a");
    assert_eq!(
        fs::read(g.root.join("agents/skills/alpha/SKILL.md")).unwrap(),
        b"# Alpha"
    );
}
