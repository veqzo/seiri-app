//! Mixed-target activation through the profile planners (ADR 0037); temporary roots only,
//! no real agent configuration or keyring access.
use seiri_core::{
    activation_apply::{
        antigravity_status_with_vault, group_status_with_vault, prepare_antigravity_with_vault,
        prepare_group_with_vault, prepare_with_vault, recover_group_with_vault,
        release_mcp_coordinated_with_vault, release_mcp_with_vault, undo_antigravity_with_vault,
        undo_codex_with_vault, undo_group_with_vault, undo_with_vault, ActivationError, GroupDraft,
        GroupRoots, GroupStatus, SkillMode,
    },
    backup_crypto::{BackupKeyError, BackupKeys},
    file_transactions::{AntigravityRoots, CodexProfileRoots, TransactionRecord},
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
    fn status(&self) -> GroupStatus {
        group_status_with_vault(&self.root.join("seiri"), self.roots(), self.vault.clone()).unwrap()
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
fn single_agent_undo_rejects_group_state() {
    let f = Fixture::new();
    f.profile(
        "all",
        "'claude','codex','antigravity'",
        "instructions='main'",
    );
    let id = f
        .prepare("all")
        .plan
        .unwrap()
        .apply(&f.store(), true)
        .unwrap()
        .id;
    let path = |name: &str| f.root.join(name);
    let codex = CodexProfileRoots::capture(
        &path("seiri"),
        &path("codex"),
        &path("agents"),
        &path("claude"),
        &path("home"),
    )
    .unwrap();
    let antigravity = AntigravityRoots::capture(
        &path("seiri"),
        &path("antigravity"),
        &path("claude"),
        &path("codex"),
        &path("agents"),
        &path("home"),
    )
    .unwrap();
    assert!(matches!(
        undo_with_vault(&path("seiri"), &path("claude"), &id, true, f.vault.clone()),
        Err(ActivationError::GroupState)
    ));
    assert!(matches!(
        undo_codex_with_vault(codex, &id, true, f.vault.clone()),
        Err(ActivationError::GroupState)
    ));
    assert!(matches!(
        undo_antigravity_with_vault(antigravity, &id, true, f.vault.clone()),
        Err(ActivationError::GroupState)
    ));
}

impl Fixture {
    fn undo_group(&self) -> Result<TransactionRecord, ActivationError> {
        undo_group_with_vault(
            &self.root.join("seiri"),
            self.roots(),
            true,
            self.vault.clone(),
        )
    }
    fn release(&self) -> Result<(), ActivationError> {
        let path = |name: &str| self.root.join(name);
        release_mcp_coordinated_with_vault(
            &path("seiri"),
            &path("claude"),
            &path("codex"),
            &path("agents"),
            &path("antigravity"),
            &path("home"),
            true,
            self.vault.clone(),
        )
    }
    fn legacy_release(&self) -> Result<(), ActivationError> {
        release_mcp_with_vault(
            &self.root.join("seiri"),
            &self.root.join("claude"),
            true,
            self.vault.clone(),
        )
    }
    fn lose_key(&self) {
        *self.vault.key.lock().unwrap() = None;
    }
    fn apply_group(&self, name: &str) -> String {
        let draft = self.prepare(name);
        assert!(draft.view.blockers.is_empty(), "{:?}", draft.view.blockers);
        draft.plan.unwrap().apply(&self.store(), true).unwrap().id
    }
}

#[test]
fn a_group_sourced_setup_can_be_replaced_by_a_new_single_or_group_activation() {
    let f = Fixture::new();
    f.profile("pair", "'claude','codex'", "instructions='main'");
    f.profile("solo", "'claude'", "instructions='main'\nskills=['helper']");
    f.profile(
        "trio",
        "'claude','codex','antigravity'",
        "instructions='main'",
    );
    let pair = f.apply_group("pair");
    // A new single activation replaces the Claude state of the group.
    let seiri = f.root.join("seiri");
    let claude = f.root.join("claude");
    let draft = prepare_with_vault(
        &f.store(),
        &seiri,
        &claude,
        "solo",
        SkillMode::Copy,
        f.vault.clone(),
    );
    assert!(draft.view.blockers.is_empty(), "{:?}", draft.view.blockers);
    draft
        .plan
        .unwrap()
        .apply(&f.store(), &seiri, &claude, true)
        .unwrap();
    assert_eq!(
        f.read("claude/skills/helper/SKILL.md").unwrap(),
        "helper skill"
    );
    // A new group activation replaces the Codex state of the first group.
    let trio = f.apply_group("trio");
    assert_ne!(pair, trio);
    assert!(f.read("antigravity/AGENTS.md").is_some());
    assert!(f.no_pending());
}

#[test]
fn group_undo_rejects_drift_without_a_change() {
    let f = Fixture::new();
    f.profile(
        "trio",
        "'claude','codex','antigravity'",
        "instructions='main'\nskills=['helper']",
    );
    f.apply_group("trio");
    f.file("codex/AGENTS.md", "edited");
    let again = f.undo_group().map(|record| record.id);
    assert!(matches!(again, Err(ActivationError::Conflict)), "{again:?}");
    assert_eq!(f.read("codex/AGENTS.md").unwrap(), "edited");
    for path in [
        "claude/CLAUDE.md",
        "antigravity/AGENTS.md",
        "claude/skills/helper/SKILL.md",
        "agents/skills/helper/SKILL.md",
        "antigravity/skills/helper/SKILL.md",
    ] {
        assert!(f.read(path).is_some(), "{path}");
    }
    assert!(f.no_pending());
}

#[test]
fn group_undo_rebinds_the_previous_antigravity_skills() {
    let f = Fixture::new();
    f.profile("anti", "'antigravity'", "skills=['other']");
    f.file("seiri/library/skills/other/SKILL.md", "other skill");
    f.profile(
        "trio",
        "'claude','codex','antigravity'",
        "instructions='main'\nskills=['helper']",
    );
    let path = |name: &str| f.root.join(name);
    let roots = AntigravityRoots::capture(
        &path("seiri"),
        &path("antigravity"),
        &path("claude"),
        &path("codex"),
        &path("agents"),
        &path("home"),
    )
    .unwrap();
    prepare_antigravity_with_vault(&f.store(), roots, "anti", SkillMode::Copy, f.vault.clone())
        .plan
        .unwrap()
        .apply(&f.store(), true)
        .unwrap();
    f.apply_group("trio");
    // The previous skill folder is replaced by a new folder with another identity.
    fs::remove_dir_all(path("antigravity/skills/other")).unwrap();
    f.file("antigravity/skills/other/SKILL.md", "other skill");
    let snapshot = [
        "claude/CLAUDE.md",
        "codex/AGENTS.md",
        "antigravity/AGENTS.md",
        "antigravity/skills/helper/SKILL.md",
        "antigravity/skills/other/SKILL.md",
    ]
    .map(|name| f.read(name));
    let backups = fs::read_dir(path("seiri/backups")).unwrap().count();
    assert!(matches!(f.undo_group(), Err(ActivationError::Conflict)));
    assert!(f.no_pending());
    assert_eq!(
        fs::read_dir(path("seiri/backups")).unwrap().count(),
        backups
    );
    assert_eq!(
        snapshot,
        [
            "claude/CLAUDE.md",
            "codex/AGENTS.md",
            "antigravity/AGENTS.md",
            "antigravity/skills/helper/SKILL.md",
            "antigravity/skills/other/SKILL.md",
        ]
        .map(|name| f.read(name))
    );
}

#[test]
fn group_undo_is_a_new_record_and_its_own_undo_restores_the_setup() {
    let f = Fixture::new();
    f.profile(
        "trio",
        "'claude','codex','antigravity'",
        "instructions='main'\nskills=['helper']",
    );
    let first = f.apply_group("trio");
    let record = f.undo_group().unwrap();
    assert_ne!(record.id, first);
    for path in [
        "claude/CLAUDE.md",
        "codex/AGENTS.md",
        "antigravity/AGENTS.md",
        "claude/skills/helper/SKILL.md",
        "agents/skills/helper/SKILL.md",
        "antigravity/skills/helper/SKILL.md",
    ] {
        assert!(f.read(path).is_none(), "{path}");
    }
    assert!(f.no_pending());
    // The Antigravity skill ownership keeps the undo record active, so undoing it
    // again is a redo under a third record.
    let redo = f.undo_group().unwrap();
    assert_ne!(redo.id, record.id);
    assert!(f.read("claude/CLAUDE.md").is_some());
}

#[test]
fn a_lost_key_release_clears_a_committed_group_and_is_idempotent() {
    let f = Fixture::new();
    f.profile("pair", "'claude','codex'", "instructions='main'");
    let id = f.apply_group("pair");
    f.lose_key();
    // The legacy release fails closed on group state.
    assert!(matches!(
        f.legacy_release(),
        Err(ActivationError::RecoveryRequired)
    ));
    f.release().unwrap();
    assert!(f.read("claude/CLAUDE.md").is_some());
    assert!(f.read("codex/AGENTS.md").is_some());
    // The states hold no MCP ownership, yet the group record is marked released and
    // is no longer undoable.
    assert!(f
        .root
        .join(format!("seiri/backups/{id}/group/mcp-released"))
        .exists());
    assert!(f.undo_group().is_err());
    // A rerun changes nothing.
    f.release().unwrap();
}

#[test]
fn the_legacy_release_fails_closed_on_a_pending_group_pointer() {
    let f = Fixture::new();
    f.file(
        "seiri/activation-pending.json",
        r#"{"groupVersion":10,"id":"1-2-3"}"#,
    );
    f.lose_key();
    assert!(matches!(
        f.legacy_release(),
        Err(ActivationError::RecoveryRequired)
    ));
    assert!(!f.no_pending());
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

#[test]
fn status_reports_idle_undoable_drifted_and_released_groups() {
    let f = Fixture::new();
    assert_eq!(f.status(), GroupStatus::default());
    f.profile("pair", "'claude','codex'", "instructions='main'");
    f.apply_group("pair");
    let status = f.status();
    assert!(status.undoable && !status.pending && !status.released && !status.release_required);
    // Drift is not part of the read-only status; the undo itself reports it.
    f.file("codex/AGENTS.md", "edited");
    assert!(f.status().undoable);
    f.lose_key();
    f.release().unwrap();
    let status = f.status();
    assert!(status.released && !status.undoable && !status.pending);
}

#[test]
fn status_reports_a_pending_group_and_the_lost_key_release() {
    let f = Fixture::new();
    f.profile("pair", "'claude','codex'", "instructions='main'");
    f.apply_group("pair");
    f.vault.backup_key(true).unwrap();
    f.file(
        "seiri/activation-pending.json",
        r#"{"groupVersion":99,"id":"unknown"}"#,
    );
    let status = f.status();
    assert!(
        status.pending && !status.undoable && !status.release_required,
        "{status:?}"
    );
    f.lose_key();
    assert!(f.status().release_required);
}

#[test]
fn single_agent_status_names_the_group_instead_of_a_generic_error() {
    let f = Fixture::new();
    f.profile("pair", "'claude','antigravity'", "instructions='main'");
    f.apply_group("pair");
    let status = antigravity_status_with_vault(
        AntigravityRoots::capture(
            &f.root.join("seiri"),
            &f.root.join("antigravity"),
            &f.root.join("claude"),
            &f.root.join("codex"),
            &f.root.join("agents"),
            &f.root.join("home"),
        )
        .unwrap(),
        f.vault.clone(),
    );
    assert!(matches!(status, Err(ActivationError::GroupState)));
    f.file(
        "seiri/activation-pending.json",
        r#"{"groupVersion":10,"id":"1-2-3"}"#,
    );
    let status = antigravity_status_with_vault(
        AntigravityRoots::capture(
            &f.root.join("seiri"),
            &f.root.join("antigravity"),
            &f.root.join("claude"),
            &f.root.join("codex"),
            &f.root.join("agents"),
            &f.root.join("home"),
        )
        .unwrap(),
        f.vault.clone(),
    );
    assert!(matches!(status, Err(ActivationError::GroupPending)));
}

#[test]
fn cached_group_plans_are_single_use_and_invalidated() {
    use seiri_core::activation_apply::PlanCache;
    let f = Fixture::new();
    f.profile("pair", "'claude','codex'", "instructions='main'");
    let mut cache = PlanCache::default();
    let token = cache
        .replace_group(f.prepare("pair"))
        .unwrap()
        .token
        .unwrap();
    assert_eq!(token.len(), 32);
    assert!(cache.take_group("wrong").is_err());
    // A wrong token consumes the slot.
    assert!(cache.take_group(&token).is_err());
    let token = cache
        .replace_group(f.prepare("pair"))
        .unwrap()
        .token
        .unwrap();
    assert!(cache.take_group(&token).is_ok());
    assert!(cache.take_group(&token).is_err());
    let old = cache
        .replace_group(f.prepare("pair"))
        .unwrap()
        .token
        .unwrap();
    let new = cache
        .replace_group(f.prepare("pair"))
        .unwrap()
        .token
        .unwrap();
    assert_ne!(old, new);
    assert!(cache.take_group(&old).is_err());
    assert!(cache.take_group(&new).is_err());
    let token = cache
        .replace_group(f.prepare("pair"))
        .unwrap()
        .token
        .unwrap();
    cache.invalidate();
    assert!(cache.take_group(&token).is_err());
}

#[test]
fn group_preview_drops_deleted_claude_managed_skill() {
    let f = Fixture::new();
    f.profile("single", "'claude'", "skills=['old']");
    f.profile(
        "trio",
        "'claude','codex','antigravity'",
        "skills=['helper']",
    );
    f.file("seiri/library/skills/old/SKILL.md", "old skill");
    let draft = prepare_with_vault(
        &f.store(),
        &f.root.join("seiri"),
        &f.root.join("claude"),
        "single",
        SkillMode::Copy,
        f.vault.clone(),
    );
    assert!(draft.view.blockers.is_empty(), "{:?}", draft.view.blockers);
    draft
        .plan
        .unwrap()
        .apply(
            &f.store(),
            &f.root.join("seiri"),
            &f.root.join("claude"),
            true,
        )
        .unwrap();
    fs::remove_file(f.root.join("claude/skills/old/SKILL.md")).unwrap();
    let draft = f.prepare("trio");
    assert!(draft.view.blockers.is_empty(), "{:?}", draft.view.blockers);
    assert!(draft.plan.is_some());
}
