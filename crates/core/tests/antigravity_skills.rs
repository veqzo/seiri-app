//! Antigravity skill activation in copy mode; synthetic roots, no real agent files.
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

struct Fixture {
    root: PathBuf,
    vault: Arc<Vault>,
}
impl Fixture {
    fn new() -> Self {
        static ID: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "seiri-antigravity-skills-{}-{}",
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
    fn draft(&self, name: &str) -> seiri_core::activation_apply::AntigravityDraft {
        prepare_antigravity_with_vault(
            &ProfileStore::new(self.root.join("seiri")),
            self.roots(),
            name,
            SkillMode::Copy,
            self.vault.clone(),
        )
    }
    fn apply(&self, name: &str) -> String {
        let draft = self.draft(name);
        assert!(draft.view.blockers.is_empty(), "{:?}", draft.view.blockers);
        draft
            .plan
            .unwrap()
            .apply(&ProfileStore::new(self.root.join("seiri")), true)
            .unwrap()
            .id
    }
    fn undo(&self, id: &str) -> Result<(), ActivationError> {
        undo_antigravity_with_vault(self.roots(), id, true, self.vault.clone()).map(|_| ())
    }
    fn skill(&self, path: &str) -> Option<Vec<u8>> {
        fs::read(self.root.join("antigravity/skills").join(path)).ok()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

fn library(f: &Fixture) {
    f.file("seiri/library/skills/sample/SKILL.md", "managed body");
    f.file("seiri/library/skills/sample/notes/extra.md", "extra");
    f.profile("a", "skills=['sample']");
    f.profile("empty", "");
}

#[test]
fn skill_round_trip_is_byte_exact() {
    let f = Fixture::new();
    library(&f);
    let a = f.apply("a");
    assert_eq!(f.skill("sample/SKILL.md").unwrap(), b"managed body");
    assert_eq!(f.skill("sample/notes/extra.md").unwrap(), b"extra");
    let b = f.apply("empty");
    assert!(f.skill("sample/SKILL.md").is_none());
    let again = f.apply("a");
    assert_eq!(f.skill("sample/SKILL.md").unwrap(), b"managed body");
    assert_eq!(f.skill("sample/notes/extra.md").unwrap(), b"extra");
    f.undo(&again).unwrap();
    assert!(f.skill("sample/SKILL.md").is_none());
    f.undo(&b).unwrap();
    assert_eq!(f.skill("sample/SKILL.md").unwrap(), b"managed body");
    f.undo(&a).unwrap();
    assert!(f.skill("sample/SKILL.md").is_none());
    assert!(f.skill("sample/notes/extra.md").is_none());
}

#[test]
fn undo_removes_every_managed_skill_file_and_leaves_foreign_siblings() {
    let f = Fixture::new();
    library(&f);
    f.file("antigravity/skills/other/SKILL.md", "foreign skill");
    let a = f.apply("a");
    let state = antigravity_status_with_vault(f.roots(), f.vault.clone()).unwrap();
    assert_eq!(state.undo_transaction.as_deref(), Some(a.as_str()));
    f.undo(&a).unwrap();
    assert!(f.skill("sample/SKILL.md").is_none());
    assert_eq!(f.skill("other/SKILL.md").unwrap(), b"foreign skill");
    // The retained, owned directory is reused; nothing is adopted or blocked.
    f.apply("a");
    assert_eq!(f.skill("sample/SKILL.md").unwrap(), b"managed body");
}

#[test]
fn foreign_directory_blocks_and_an_empty_folder_is_never_adopted() {
    for contents in [Some("foreign"), None] {
        let f = Fixture::new();
        library(&f);
        match contents {
            Some(text) => f.file("antigravity/skills/sample/SKILL.md", text),
            None => fs::create_dir_all(f.root.join("antigravity/skills/sample")).unwrap(),
        }
        let draft = f.draft("a");
        assert!(draft.plan.is_none());
        assert!(draft
            .view
            .blockers
            .contains(&ActivationError::SkillFolderExists.to_string()));
        assert_eq!(
            f.skill("sample/SKILL.md").as_deref(),
            contents.map(str::as_bytes)
        );
        assert!(!f
            .root
            .join("seiri/antigravity-activation-state.json")
            .exists());
    }
}

#[test]
fn identity_mismatch_on_reopen_is_a_conflict_that_writes_nothing() {
    let f = Fixture::new();
    library(&f);
    f.apply("a");
    let state = fs::read(f.root.join("seiri/antigravity-activation-state.json")).unwrap();
    // Swap the bound directory for a different one with the same content.
    fs::rename(
        f.root.join("antigravity/skills/sample"),
        f.root.join("antigravity/old-sample"),
    )
    .unwrap();
    f.file("antigravity/skills/sample/SKILL.md", "managed body");
    let draft = f.draft("empty");
    assert!(draft.plan.is_none());
    assert!(draft
        .view
        .blockers
        .contains(&ActivationError::Conflict.to_string()));
    assert_eq!(
        antigravity_status_with_vault(f.roots(), f.vault.clone()).err(),
        Some(ActivationError::Conflict)
    );
    assert_eq!(f.skill("sample/SKILL.md").unwrap(), b"managed body");
    assert_eq!(
        fs::read(f.root.join("seiri/antigravity-activation-state.json")).unwrap(),
        state
    );
}

#[test]
fn drift_of_a_managed_skill_file_blocks_the_switch() {
    let f = Fixture::new();
    library(&f);
    f.apply("a");
    f.file("antigravity/skills/sample/SKILL.md", "edited outside");
    assert!(f.draft("empty").plan.is_none());
    assert_eq!(f.skill("sample/SKILL.md").unwrap(), b"edited outside");
}

#[test]
fn lost_key_release_keeps_skills_and_is_idempotent() {
    let f = Fixture::new();
    f.file(
        "home/.claude.json",
        r#"{"mcpServers":{"alpha":{"command":"one"}}}"#,
    );
    McpLibrary::new(f.root.join("seiri"))
        .import_claude(&f.root.join("home"), &mut f.vault.as_ref())
        .unwrap();
    f.file("seiri/library/skills/sample/SKILL.md", "managed body");
    f.profile("a", "skills=['sample']\nmcp=['alpha']");
    f.file("antigravity/mcp_config.json", "{}\n");
    let a = f.apply("a");
    *f.vault.key.lock().unwrap() = None;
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
    let state = fs::read(f.root.join("seiri/antigravity-activation-state.json")).unwrap();
    release().unwrap();
    assert_eq!(
        fs::read(f.root.join("seiri/antigravity-activation-state.json")).unwrap(),
        state
    );
    assert_eq!(f.skill("sample/SKILL.md").unwrap(), b"managed body");
    assert!(!f.root.join("seiri/backup-key-in-use").exists());
    f.undo(&a).unwrap();
    assert!(f.skill("sample/SKILL.md").is_none());
}
