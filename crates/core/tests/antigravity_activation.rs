//! Antigravity profile fixtures; no real agent configuration or keyring access.
use seiri_core::{
    activation_apply::{
        antigravity_status_with_vault, prepare_antigravity_with_vault, undo_antigravity_with_vault,
        ActivationError, SkillMode,
    },
    backup_crypto::{BackupKeyError, BackupKeys},
    file_transactions::AntigravityRoots,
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
    reads: AtomicU64,
    secrets: Mutex<BTreeMap<String, Vec<u8>>>,
}
impl SecretReader for Vault {
    fn read(&self, id: &str) -> Result<Zeroizing<Vec<u8>>, SecretReadError> {
        self.reads.fetch_add(1, Ordering::Relaxed);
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

struct Fixture {
    root: PathBuf,
    vault: Arc<Vault>,
}
impl Fixture {
    fn new() -> Self {
        static ID: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "seiri-antigravity-profile-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        for path in ["seiri", "antigravity", "codex", "agents", "claude", "home"] {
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
            &format!("name='{name}'\nscope='global'\ntargets=['antigravity']\n{fields}"),
        );
    }
    fn roots(&self) -> AntigravityRoots {
        AntigravityRoots::capture(
            &self.root.join("seiri"),
            &self.root.join("antigravity"),
            &self.root.join("claude"),
            &self.root.join("codex"),
            &self.root.join("agents"),
            &self.root.join("home"),
        )
        .unwrap()
    }
    fn store(&self) -> ProfileStore {
        ProfileStore::new(self.root.join("seiri"))
    }
    fn apply(&self, name: &str) -> String {
        let draft = prepare_antigravity_with_vault(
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
fn invalid_markers_block_with_a_clear_message_and_change_nothing() {
    let f = Fixture::new();
    f.profile("a", "instructions='first'");
    f.file("antigravity/AGENTS.md", "foreign");
    for source in [
        "<!-- seiri:agent=antigravity -->\nunclosed",
        "<!-- seiri:agent=other -->\nx\n<!-- /seiri -->",
        "<!-- /seiri -->",
        "<!-- seiri :agent=antigravity -->\nx\n<!-- /seiri -->",
        "a\rb",
    ] {
        f.file("seiri/library/instructions/first.md", source);
        let draft = prepare_antigravity_with_vault(
            &f.store(),
            f.roots(),
            "a",
            SkillMode::Copy,
            f.vault.clone(),
        );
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
            fs::read(f.root.join("antigravity/AGENTS.md")).unwrap(),
            b"foreign"
        );
    }
}

#[test]
fn foreign_skill_and_stale_instruction_block_without_overwriting() {
    let f = Fixture::new();
    f.profile("skill", "skills=['sample']");
    f.file("seiri/library/skills/sample/SKILL.md", "managed");
    f.file("antigravity/skills/sample/SKILL.md", "foreign");
    let draft = prepare_antigravity_with_vault(
        &f.store(),
        f.roots(),
        "skill",
        SkillMode::Copy,
        f.vault.clone(),
    );
    assert!(draft.plan.is_none());
    assert_eq!(
        fs::read(f.root.join("antigravity/skills/sample/SKILL.md")).unwrap(),
        b"foreign"
    );

    f.profile("instruction", "instructions='one'");
    f.file("seiri/library/instructions/one.md", "managed");
    f.apply("instruction");
    f.file("antigravity/AGENTS.md", "outside edit");
    let draft = prepare_antigravity_with_vault(
        &f.store(),
        f.roots(),
        "instruction",
        SkillMode::Copy,
        f.vault.clone(),
    );
    assert!(draft.plan.is_none());
    assert_eq!(
        fs::read(f.root.join("antigravity/AGENTS.md")).unwrap(),
        b"outside edit"
    );
}

fn import(f: &Fixture) {
    f.file("home/.claude.json", r#"{"mcpServers":{"alpha":{"command":"one"},"beta":{"command":"two"},"remote":{"type":"http","url":"https://example.test/mcp"}}}"#);
    McpLibrary::new(f.root.join("seiri"))
        .import_claude(&f.root.join("home"), &mut f.vault.as_ref())
        .unwrap();
}
fn config(f: &Fixture) -> Vec<u8> {
    fs::read(f.root.join("antigravity/mcp_config.json")).unwrap()
}
fn draft(f: &Fixture, name: &str) -> seiri_core::activation_apply::AntigravityDraft {
    prepare_antigravity_with_vault(
        &f.store(),
        f.roots(),
        name,
        SkillMode::Copy,
        f.vault.clone(),
    )
}
#[test]
fn mcp_takeover_switches_and_undo_are_byte_exact() {
    let f = Fixture::new();
    import(&f);
    f.profile("a", "mcp=['alpha']");
    f.profile("b", "mcp=['beta','remote']");
    f.profile("empty", "");
    let original = r#"{ "unknown": [1, {"token":"fake"}], "mcpServers": {"alpha" : {"command" : "foreign"}, "foreign":{"oauth":{"fake":"keep"}}}}"#;
    f.file("antigravity/mcp_config.json", original);
    let a = f.apply("a");
    let bytes_a = config(&f);
    assert!(String::from_utf8_lossy(&bytes_a).contains("\"disabled\": false"));
    let b = f.apply("b");
    let bytes_b = config(&f);
    assert!(String::from_utf8_lossy(&bytes_b).contains("serverUrl"));
    assert!(!String::from_utf8_lossy(&bytes_b).contains("httpUrl"));
    let again = f.apply("a");
    assert_eq!(config(&f), bytes_a);
    undo_antigravity_with_vault(f.roots(), &again, true, f.vault.clone()).unwrap();
    assert_eq!(config(&f), bytes_b);
    undo_antigravity_with_vault(f.roots(), &b, true, f.vault.clone()).unwrap();
    assert_eq!(config(&f), bytes_a);
    undo_antigravity_with_vault(f.roots(), &a, true, f.vault.clone()).unwrap();
    assert_eq!(config(&f), original.as_bytes());
    f.apply("a");
    f.apply("empty");
    assert_eq!(config(&f), original.as_bytes());
}
#[test]
fn mcp_drift_releases_or_replaces_and_preserves_foreign_bytes() {
    let f = Fixture::new();
    import(&f);
    f.profile("a", "mcp=['alpha']");
    f.profile("empty", "");
    f.file("antigravity/mcp_config.json", "{}\n");
    f.apply("a");
    let changed = String::from_utf8(config(&f))
        .unwrap()
        .replace("one", "external");
    f.file("antigravity/mcp_config.json", &changed);
    let preview = draft(&f, "empty");
    assert!(preview.plan.is_some(), "{:?}", preview.view.blockers);
    preview.plan.unwrap().apply(&f.store(), true).unwrap();
    assert_eq!(config(&f), changed.as_bytes());
    f.apply("a");
    assert!(!String::from_utf8_lossy(&config(&f)).contains("external"));
    f.apply("empty");
    assert_eq!(config(&f), changed.as_bytes());
}
#[test]
fn per_server_undo_preserves_foreign_changes_and_blocks_owned_drift() {
    let f = Fixture::new();
    import(&f);
    f.profile("a", "mcp=['alpha']");
    f.file("antigravity/mcp_config.json", "{}\n");
    let a = f.apply("a");
    let current = String::from_utf8(config(&f)).unwrap();
    let changed = current.replacen('{', "{\"foreign\":true,", 1);
    f.file("antigravity/mcp_config.json", &changed);
    undo_antigravity_with_vault(f.roots(), &a, true, f.vault.clone()).unwrap();
    assert!(String::from_utf8_lossy(&config(&f)).contains("foreign"));
    assert!(!String::from_utf8_lossy(&config(&f)).contains("alpha"));
    let b = f.apply("a");
    let drift = String::from_utf8(config(&f))
        .unwrap()
        .replace("one", "external");
    f.file("antigravity/mcp_config.json", &drift);
    assert_eq!(
        undo_antigravity_with_vault(f.roots(), &b, true, f.vault.clone())
            .err()
            .unwrap(),
        ActivationError::Conflict
    );
    assert_eq!(config(&f), drift.as_bytes());
}
#[test]
fn malformed_live_json_blocks_before_resolving_secrets() {
    let f = Fixture::new();
    import(&f);
    f.profile("a", "mcp=['alpha']");
    for live in [
        r#"{"x":1,"x":2}"#,
        r#"{"mcpServers":{"a":{},"a":{}}}"#,
        r#"{"mcpServers":[]}"#,
        "bad",
    ] {
        f.file("antigravity/mcp_config.json", live);
        f.vault.reads.store(0, Ordering::Relaxed);
        assert!(draft(&f, "a").plan.is_none());
        assert_eq!(f.vault.reads.load(Ordering::Relaxed), 0);
        assert_eq!(config(&f), live.as_bytes());
    }
}
#[test]
fn acknowledgements_gate_all_mutations_and_absent_config_undo_fails_closed() {
    let f = Fixture::new();
    import(&f);
    f.profile("a", "mcp=['alpha']");
    assert_eq!(
        draft(&f, "a")
            .plan
            .unwrap()
            .apply(&f.store(), false)
            .err()
            .unwrap(),
        ActivationError::Acknowledge
    );
    assert!(!f.root.join("antigravity/mcp_config.json").exists());
    let a = f.apply("a");
    let before = config(&f);
    assert_eq!(
        undo_antigravity_with_vault(f.roots(), &a, false, f.vault.clone())
            .err()
            .unwrap(),
        ActivationError::Acknowledge
    );
    assert_eq!(
        undo_antigravity_with_vault(f.roots(), &a, true, f.vault.clone())
            .err()
            .unwrap(),
        ActivationError::Conflict
    );
    assert_eq!(config(&f), before);
}
#[test]
fn lost_key_release_is_idempotent_and_never_opens_the_config() {
    let f = Fixture::new();
    import(&f);
    f.profile("a", "mcp=['alpha']\ninstructions='one'");
    f.file("seiri/library/instructions/one.md", "instructions");
    f.file("antigravity/mcp_config.json", "{}\n");
    let a = f.apply("a");
    let before = config(&f);
    *f.vault.key.lock().unwrap() = None;
    // An unreadable config target proves release has no live-config access.
    fs::remove_file(f.root.join("antigravity/mcp_config.json")).unwrap();
    fs::create_dir(f.root.join("antigravity/mcp_config.json")).unwrap();
    let release = || {
        seiri_core::activation_apply::release_mcp_coordinated_with_vault(
            &f.root.join("seiri"),
            &f.root.join("claude"),
            &f.root.join("codex"),
            &f.root.join("agents"),
            &f.root.join("antigravity"),
            &f.root.join("home"),
            true,
            f.vault.clone(),
        )
    };
    release().unwrap();
    release().unwrap();
    assert!(!f.root.join("seiri/backup-key-in-use").exists());
    assert!(f.root.join("antigravity/mcp_config.json").is_dir());
    fs::remove_dir(f.root.join("antigravity/mcp_config.json")).unwrap();
    fs::write(f.root.join("antigravity/mcp_config.json"), &before).unwrap();
    undo_antigravity_with_vault(f.roots(), &a, true, f.vault.clone()).unwrap();
    assert_eq!(config(&f), before);
    assert!(!f.root.join("antigravity/AGENTS.md").exists());
}
#[test]
fn only_exact_global_antigravity_targets_are_admitted_and_large_instructions_warn() {
    let f = Fixture::new();
    for targets in ["['claude']", "['codex']", "['antigravity','claude']"] {
        f.file(
            "seiri/profiles/a.toml",
            &format!("name='a'\nscope='global'\ntargets={targets}\n"),
        );
        assert!(draft(&f, "a").plan.is_none());
    }
    f.profile("a", "instructions='one'");
    f.file("seiri/library/instructions/one.md", &"x".repeat(24001));
    let preview = draft(&f, "a");
    assert!(preview.plan.is_some());
    assert!(preview.view.shadowing.iter().any(|s| s.contains("24,000")));
}

#[test]
fn protected_maps_render_sorted_and_reject_duplicate_keys_before_any_write() {
    for (server, field) in [
        (
            r#"{"command":"run","args":["a"],"env":{"Z":"fake-z","A":"fake-a"}}"#,
            "env",
        ),
        (
            r#"{"type":"http","url":"https://example.test/mcp","headers":{"Z":"fake-z","A":"fake-a"}}"#,
            "headers",
        ),
    ] {
        let f = Fixture::new();
        f.file(
            "home/.claude.json",
            &format!("{{\"mcpServers\":{{\"alpha\":{server}}}}}"),
        );
        McpLibrary::new(f.root.join("seiri"))
            .import_claude(&f.root.join("home"), &mut f.vault.as_ref())
            .unwrap();
        f.profile("a", "mcp=['alpha']");
        f.file("antigravity/mcp_config.json", "{}\n");
        let preview = draft(&f, "a");
        assert!(preview.plan.is_some(), "{:?}", preview.view.blockers);
        preview.plan.unwrap().apply(&f.store(), true).unwrap();
        let rendered = String::from_utf8(config(&f)).unwrap();
        assert!(rendered.find("\"A\"").unwrap() < rendered.find("\"Z\"").unwrap());
        assert!(rendered.contains("\n      \"disabled\": false"));
        let before = config(&f);
        for (id, bytes) in f.vault.secrets.lock().unwrap().iter_mut() {
            if id.ends_with(&format!("-{field}")) {
                *bytes = br#"{"duplicate":"one","duplicate":"two"}"#.to_vec();
            }
        }
        f.vault.reads.store(0, Ordering::Relaxed);
        assert!(draft(&f, "a").plan.is_none());
        assert!(f.vault.reads.load(Ordering::Relaxed) > 0);
        assert_eq!(config(&f), before);
    }
}
#[test]
fn unsupported_document_metadata_blocks_before_any_secret_read() {
    for server in [
        r#"{"type":"sse","url":"https://example.test/mcp"}"#,
        r#"{"command":"run","oauth":{"fake":"value"}}"#,
        r#"{"command":"run","httpUrl":"https://example.test/mcp"}"#,
    ] {
        let f = Fixture::new();
        f.file(
            "home/.claude.json",
            &format!("{{\"mcpServers\":{{\"alpha\":{server}}}}}"),
        );
        McpLibrary::new(f.root.join("seiri"))
            .import_claude(&f.root.join("home"), &mut f.vault.as_ref())
            .unwrap();
        f.profile("a", "mcp=['alpha']");
        f.file("antigravity/mcp_config.json", "{}\n");
        f.vault.reads.store(0, Ordering::Relaxed);
        assert!(draft(&f, "a").plan.is_none());
        assert_eq!(f.vault.reads.load(Ordering::Relaxed), 0);
        assert_eq!(config(&f), b"{}\n");
    }
}
#[test]
fn instruction_sections_are_antigravity_specific_and_round_trip_exactly() {
    let f = Fixture::new();
    f.profile("a", "instructions='one'");
    f.profile("b", "instructions='two'");
    f.file("seiri/library/instructions/one.md","common\r\n<!-- seiri:agent=claude -->\nC\n<!-- /seiri -->\n<!-- seiri:agent=antigravity -->\nG\r\n<!-- /seiri -->\ntail");
    f.file("seiri/library/instructions/two.md", "other");
    f.file("antigravity/AGENTS.md", "baseline\r\n");
    let a = f.apply("a");
    let expected = b"common\r\nG\r\ntail";
    assert_eq!(
        fs::read(f.root.join("antigravity/AGENTS.md")).unwrap(),
        expected
    );
    let b = f.apply("b");
    let again = f.apply("a");
    assert_eq!(
        fs::read(f.root.join("antigravity/AGENTS.md")).unwrap(),
        expected
    );
    for id in [&again, &b, &a] {
        undo_antigravity_with_vault(f.roots(), id, true, f.vault.clone()).unwrap();
    }
    assert_eq!(
        fs::read(f.root.join("antigravity/AGENTS.md")).unwrap(),
        b"baseline\r\n"
    );
}
#[test]
fn whitespace_reformat_is_not_drift_and_stale_secrets_block_apply() {
    let f = Fixture::new();
    import(&f);
    f.profile("a", "mcp=['alpha']");
    f.profile("empty", "");
    f.file("antigravity/mcp_config.json", "{}\n");
    f.apply("a");
    let value: serde_json::Value = serde_json::from_slice(&config(&f)).unwrap();
    f.file(
        "antigravity/mcp_config.json",
        &serde_json::to_string_pretty(&value).unwrap(),
    );
    let preview = draft(&f, "a");
    assert!(preview.view.mcp.iter().all(|r| !r.changed_outside));
    assert!(preview.plan.is_some());
    let plan = preview.plan.unwrap();
    for (id, bytes) in f.vault.secrets.lock().unwrap().iter_mut() {
        if id.ends_with("-command") {
            *bytes = br#""changed""#.to_vec();
        }
    }
    let before = config(&f);
    assert!(plan.apply(&f.store(), true).is_err());
    assert_eq!(config(&f), before);
}

#[test]
fn foreign_skill_junction_and_hardlinked_support_are_never_followed() {
    let f = Fixture::new();
    f.profile("a", "skills=['sample']");
    f.file("seiri/library/skills/sample/SKILL.md", "managed");
    f.file("outside/SKILL.md", "foreign");
    #[cfg(windows)]
    junction::create(f.root.join("outside"), f.root.join("antigravity/skills")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(f.root.join("outside"), f.root.join("antigravity/skills")).unwrap();
    assert!(draft(&f, "a").plan.is_none());
    assert_eq!(
        fs::read(f.root.join("outside/SKILL.md")).unwrap(),
        b"foreign"
    );
    #[cfg(windows)]
    junction::delete(f.root.join("antigravity/skills")).unwrap();
    #[cfg(unix)]
    fs::remove_file(f.root.join("antigravity/skills")).unwrap();
    fs::remove_file(f.root.join("seiri/library/skills/sample/SKILL.md")).unwrap();
    fs::hard_link(
        f.root.join("outside/SKILL.md"),
        f.root.join("seiri/library/skills/sample/SKILL.md"),
    )
    .unwrap();
    assert!(draft(&f, "a").plan.is_none());
    assert!(!f.root.join("antigravity/skills/sample").exists());
}
#[test]
fn legacy_release_refuses_active_antigravity_ownership() {
    let f = Fixture::new();
    import(&f);
    f.profile("a", "mcp=['alpha']");
    f.file("antigravity/mcp_config.json", "{}\n");
    f.apply("a");
    *f.vault.key.lock().unwrap() = None;
    assert!(seiri_core::activation_apply::release_mcp_with_vault(
        &f.root.join("seiri"),
        &f.root.join("claude"),
        true,
        f.vault.clone()
    )
    .is_err());
    assert!(f.root.join("seiri/backup-key-in-use").exists());
}

#[test]
fn direct_codex_release_keeps_the_legacy_antigravity_state_guard() {
    let f = Fixture::new();
    import(&f);
    f.profile("a", "mcp=['alpha']");
    f.file("antigravity/mcp_config.json", "{}\n");
    f.apply("a");
    *f.vault.key.lock().unwrap() = None;
    let codex = seiri_core::file_transactions::FileTransactions::open_codex_with_keys(
        &f.root.join("seiri"),
        &f.root.join("codex"),
        f.vault.clone(),
    )
    .unwrap();
    assert!(codex.release_codex_pending(true).is_err());
    assert!(f.root.join("seiri/backup-key-in-use").exists());
}
#[test]
fn foreign_empty_skill_directory_blocks_without_provenance() {
    let f = Fixture::new();
    f.profile("a", "skills=['sample']");
    f.file("seiri/library/skills/sample/SKILL.md", "managed");
    fs::create_dir_all(f.root.join("antigravity/skills/sample")).unwrap();
    let preview = draft(&f, "a");
    assert!(preview.plan.is_none());
    assert_eq!(
        preview.view.blockers,
        vec![ActivationError::SkillFolderExists.to_string()]
    );
    assert_eq!(
        fs::read(f.root.join("seiri/library/skills/sample/SKILL.md")).unwrap(),
        b"managed"
    );
    assert_eq!(
        fs::read_dir(f.root.join("antigravity/skills/sample"))
            .unwrap()
            .count(),
        0
    );
    assert!(!f.root.join("antigravity/AGENTS.md").exists());
    assert!(f.root.join("antigravity/skills/sample").is_dir());
    assert!(!f.root.join("antigravity/skills/sample/SKILL.md").exists());
}
#[test]
fn legacy_recovery_refuses_antigravity_state_even_without_pending() {
    let f = Fixture::new();
    f.profile("a", "instructions='managed'");
    f.file("seiri/library/instructions/managed.md", "managed");
    f.apply("a");
    assert!(seiri_core::activation_apply::recover_with_vault(
        &f.root.join("seiri"),
        &f.root.join("claude"),
        true,
        f.vault.clone()
    )
    .is_err());
}

#[test]
fn skill_preview_mutates_nothing() {
    let f = Fixture::new();
    import(&f);
    f.profile("skilled", "skills=['sample']\nmcp=['alpha']");
    f.file("seiri/library/skills/sample/SKILL.md", "managed");
    f.file("antigravity/mcp_config.json", "{ }\n");
    let before = fs::read(f.root.join("antigravity/mcp_config.json")).unwrap();
    let draft = draft(&f, "skilled");
    assert!(draft.plan.is_some(), "{:?}", draft.view.blockers);
    assert_eq!(
        fs::read(f.root.join("antigravity/mcp_config.json")).unwrap(),
        before
    );
    assert!(!f.root.join("antigravity/skills").exists());
    assert!(!f
        .root
        .join("seiri/antigravity-activation-state.json")
        .exists());
    assert!(!f.root.join("seiri/backup-key-in-use").exists());
}

#[test]
fn cached_antigravity_plans_are_single_use_and_invalidated() {
    use seiri_core::activation_apply::PlanCache;
    let f = Fixture::new();
    f.profile("a", "instructions='one'");
    f.file("seiri/library/instructions/one.md", "managed");
    let mut cache = PlanCache::default();
    let token = cache
        .replace_antigravity(draft(&f, "a"))
        .unwrap()
        .token
        .unwrap();
    assert_eq!(token.len(), 32);
    assert!(cache.take_antigravity(&token).is_ok());
    assert!(cache.take_antigravity(&token).is_err());
    let old = cache
        .replace_antigravity(draft(&f, "a"))
        .unwrap()
        .token
        .unwrap();
    let new = cache
        .replace_antigravity(draft(&f, "a"))
        .unwrap()
        .token
        .unwrap();
    assert_ne!(old, new);
    assert!(cache.take_antigravity(&old).is_err());
    assert!(cache.take_antigravity(&new).is_err());
    let token = cache
        .replace_antigravity(draft(&f, "a"))
        .unwrap()
        .token
        .unwrap();
    cache.invalidate();
    assert!(cache.take_antigravity(&token).is_err());
}

#[test]
fn status_allows_undo_when_the_active_profile_now_contains_skills() {
    let f = Fixture::new();
    f.profile("a", "instructions='one'");
    f.file("seiri/library/instructions/one.md", "managed");
    f.file("antigravity/AGENTS.md", "original");
    let id = f.apply("a");
    f.profile("a", "skills=['sample']");
    assert!(draft(&f, "a").plan.is_none());
    let status = antigravity_status_with_vault(f.roots(), f.vault.clone()).unwrap();
    assert_eq!(status.undo_transaction.as_deref(), Some(id.as_str()));
    assert!(!status.recovery_required);
    assert_eq!(f.vault.reads.load(Ordering::Relaxed), 0);
    undo_antigravity_with_vault(f.roots(), &id, true, f.vault.clone()).unwrap();
    assert_eq!(
        fs::read(f.root.join("antigravity/AGENTS.md")).unwrap(),
        b"original"
    );
}

#[test]
fn activation_preview_serializes_no_absolute_root() {
    let f = Fixture::new();
    f.profile("a", "instructions='one'");
    f.file("seiri/library/instructions/one.md", "managed");
    let mut cache = seiri_core::activation_apply::PlanCache::default();
    let preview = cache.replace_antigravity(draft(&f, "a")).unwrap();
    let bytes = serde_json::to_string(&preview).unwrap();
    assert!(!bytes.contains(&f.root.to_string_lossy().replace('\\', "\\\\")));
    assert!(!bytes.contains("antigravityHome"));
}

#[test]
fn status_offers_mcp_release_only_when_the_backup_key_is_unreadable() {
    let f = Fixture::new();
    import(&f);
    f.profile("a", "mcp=['alpha']");
    f.file("antigravity/mcp_config.json", "{}\n");
    f.apply("a");
    let status = antigravity_status_with_vault(f.roots(), f.vault.clone()).unwrap();
    assert!(!status.mcp_release);
    *f.vault.key.lock().unwrap() = None;
    let status = antigravity_status_with_vault(f.roots(), f.vault.clone()).unwrap();
    assert!(status.mcp_release);
}
