//! Mixed-target activation through the profile planners (ADR 0037); temporary roots only,
//! no real agent configuration or keyring access.
use seiri_core::{
    activation_apply::{
        prepare_group_with_vault, recover_group_with_vault, ActivationError, GroupDraft, GroupRoots,
    },
    backup_crypto::{BackupKeyError, BackupKeys},
    mcp::{SecretCleanupError, SecretReadError, SecretReader, SecretStore, SecretWriteError},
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
            "seiri-group-activation-{}-{}",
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
    fn read(&self, path: &str) -> Option<String> {
        fs::read_to_string(self.root.join(path)).ok()
    }
    fn profile(&self, name: &str, targets: &str, fields: &str) {
        self.file(
            &format!("seiri/profiles/{name}.toml"),
            &format!("name='{name}'\nscope='global'\ntargets=[{targets}]\n{fields}"),
        );
        self.file("seiri/library/instructions/main.md", "shared instructions");
        self.file("seiri/library/skills/helper/SKILL.md", "helper skill");
    }
    fn roots(&self) -> GroupRoots {
        let path = |name: &str| self.root.join(name);
        GroupRoots::capture(
            &path("seiri"),
            &path("claude"),
            &path("codex"),
            &path("agents"),
            &path("antigravity"),
            &path("home"),
        )
        .unwrap()
    }
    fn store(&self) -> ProfileStore {
        ProfileStore::new(self.root.join("seiri"))
    }
    fn prepare(&self, name: &str) -> GroupDraft {
        prepare_group_with_vault(
            &self.store(),
            &self.root.join("seiri"),
            self.roots(),
            name,
            self.vault.clone(),
        )
    }
    fn recover(&self, acknowledged: bool) -> Result<(), ActivationError> {
        recover_group_with_vault(
            &self.root.join("seiri"),
            self.roots(),
            acknowledged,
            self.vault.clone(),
        )
    }
    fn no_pending(&self) -> bool {
        fs::symlink_metadata(self.root.join("seiri/activation-pending.json")).is_err()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

#[test]
fn two_and_three_agent_profiles_activate_through_one_group() {
    let f = Fixture::new();
    f.profile(
        "pair",
        "'claude','codex'",
        "instructions='main'\nskills=['helper']",
    );
    let draft = f.prepare("pair");
    assert!(draft.view.blockers.is_empty(), "{:?}", draft.view.blockers);
    assert!(f.read("claude/CLAUDE.md").is_none());
    let id = draft.plan.unwrap().apply(&f.store(), true).unwrap().id;
    assert!(f
        .read("claude/CLAUDE.md")
        .unwrap()
        .contains("shared instructions"));
    assert_eq!(
        f.read("claude/skills/helper/SKILL.md").unwrap(),
        "helper skill"
    );
    assert!(f
        .read("codex/AGENTS.md")
        .unwrap()
        .contains("shared instructions"));
    assert_eq!(
        f.read("agents/skills/helper/SKILL.md").unwrap(),
        "helper skill"
    );
    assert!(f.read("antigravity/AGENTS.md").is_none());
    assert!(f.no_pending());
    assert!(f
        .root
        .join(format!("seiri/backups/{id}/group/completed"))
        .exists());

    let f = Fixture::new();
    f.profile(
        "trio",
        "'claude','codex','antigravity'",
        "instructions='main'\nskills=['helper']",
    );
    let draft = f.prepare("trio");
    assert!(draft.view.blockers.is_empty(), "{:?}", draft.view.blockers);
    draft.plan.unwrap().apply(&f.store(), true).unwrap();
    for path in [
        "claude/CLAUDE.md",
        "codex/AGENTS.md",
        "antigravity/AGENTS.md",
    ] {
        assert!(
            f.read(path).unwrap().contains("shared instructions"),
            "{path}"
        );
    }
    for path in [
        "claude/skills/helper/SKILL.md",
        "agents/skills/helper/SKILL.md",
        "antigravity/skills/helper/SKILL.md",
    ] {
        assert_eq!(f.read(path).unwrap(), "helper skill", "{path}");
    }
    assert!(f.no_pending());
    f.recover(true).unwrap();
}

#[test]
fn a_failing_participant_blocks_the_group_and_writes_nothing() {
    let f = Fixture::new();
    f.profile(
        "trio",
        "'claude','codex','antigravity'",
        "instructions='main'\nskills=['helper']",
    );
    f.file("claude/CLAUDE.md", "<!-- seiri:agent=claude -->\nunclosed");
    let draft = f.prepare("trio");
    assert!(draft.plan.is_none());
    assert!(draft
        .view
        .blockers
        .contains(&ActivationError::InstructionSections.to_string()));
    for path in [
        "codex/AGENTS.md",
        "agents/skills/helper/SKILL.md",
        "antigravity/AGENTS.md",
        "antigravity/skills/helper/SKILL.md",
    ] {
        assert!(f.read(path).is_none(), "{path}");
    }
    assert!(!f.root.join("agents/skills").exists());
    assert_eq!(
        f.read("claude/CLAUDE.md").unwrap(),
        "<!-- seiri:agent=claude -->\nunclosed"
    );
    assert!(f.no_pending());
}

#[test]
fn unsupported_profile_shapes_block_every_participant() {
    let f = Fixture::new();
    f.profile("agents", "'claude','codex'", "agents=['reviewer']");
    f.profile("single", "'codex'", "instructions='main'");
    for name in ["agents", "single"] {
        let draft = f.prepare(name);
        assert!(draft.plan.is_none(), "{name}");
        assert!(!draft.view.blockers.is_empty(), "{name}");
    }
    assert!(f.read("claude/CLAUDE.md").is_none());
    assert!(f.read("codex/AGENTS.md").is_none());
}

#[test]
fn planning_over_a_group_owned_state_names_the_group() {
    let f = Fixture::new();
    f.profile("pair", "'claude','codex'", "instructions='main'");
    f.prepare("pair")
        .plan
        .unwrap()
        .apply(&f.store(), true)
        .unwrap();
    let draft = f.prepare("pair");
    assert!(draft.plan.is_none());
    assert!(draft
        .view
        .blockers
        .contains(&ActivationError::GroupState.to_string()));
    assert!(f
        .read("claude/CLAUDE.md")
        .unwrap()
        .contains("shared instructions"));
}

#[test]
fn recovery_does_nothing_when_idle_and_keeps_an_unknown_pointer() {
    let f = Fixture::new();
    f.recover(true).unwrap();
    assert!(f.recover(false).is_err());
    f.file(
        "seiri/activation-pending.json",
        r#"{"groupVersion":99,"id":"unknown"}"#,
    );
    assert!(f.recover(true).is_err());
    assert!(!f.no_pending());
}

#[test]
fn group_roots_reject_overlapping_or_home_roots() {
    let f = Fixture::new();
    let path = |name: &str| f.root.join(name);
    fs::create_dir_all(path("antigravity/claude")).unwrap();
    // Claude inside the Antigravity config home.
    assert!(GroupRoots::capture(
        &path("seiri"),
        &path("antigravity/claude"),
        &path("codex"),
        &path("agents"),
        &path("antigravity"),
        &path("home"),
    )
    .is_err());
    // A managed root equal to the user home.
    assert!(GroupRoots::capture(
        &path("seiri"),
        &path("home"),
        &path("codex"),
        &path("agents"),
        &path("antigravity"),
        &path("home"),
    )
    .is_err());
}
