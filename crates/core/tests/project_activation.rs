//! Project file activation (ADR 0027). All file I/O stays in synthetic temporary roots.
use seiri_core::{
    activation_apply::{self, ActivationError, Draft},
    profile_store::StoreError,
    project_store::ProjectStore,
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

struct Fixture {
    root: PathBuf,
    project: String,
}
impl Fixture {
    fn new() -> Self {
        static ID: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "seiri-project-apply-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("home/.claude")).unwrap();
        fs::create_dir_all(root.join("work/app")).unwrap();
        let store = ProjectStore::new(root.join("home/.seiri"), root.join("home"));
        let project = store.register(&root.join("work/app")).unwrap().id;
        Self { root, project }
    }
    fn seiri(&self) -> PathBuf {
        self.root.join("home/.seiri")
    }
    fn claude(&self) -> PathBuf {
        self.root.join("home/.claude")
    }
    fn app(&self) -> PathBuf {
        self.root.join("work/app")
    }
    fn store(&self) -> ProjectStore {
        ProjectStore::new(self.seiri(), self.root.join("home"))
    }
    fn file(&self, path: &Path, bytes: impl AsRef<[u8]>) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    fn library(&self, relative: &str, bytes: impl AsRef<[u8]>) {
        self.file(&self.seiri().join("library").join(relative), bytes);
    }
    fn profile(&self, name: &str, fields: &str) {
        let path = self
            .seiri()
            .join("projects")
            .join(&self.project)
            .join("profiles")
            .join(format!("{name}.toml"));
        self.file(
            &path,
            format!("name='{name}'\nscope='project'\ntargets=['claude']\n{fields}"),
        );
    }
    fn draft(&self, name: &str) -> Draft {
        activation_apply::prepare_project(
            &self.store(),
            &self.project,
            &self.seiri(),
            &self.claude(),
            name,
        )
    }
    fn apply(&self, name: &str) -> String {
        let draft = self.draft(name);
        assert!(draft.view.blockers.is_empty(), "{:?}", draft.view.blockers);
        draft
            .plan
            .unwrap()
            .apply_project(&self.store(), &self.seiri(), &self.claude(), true)
            .unwrap()
            .id
    }
    fn undo(&self, id: &str) -> Result<(), ActivationError> {
        activation_apply::undo_project(
            &self.store(),
            &self.project,
            &self.seiri(),
            &self.claude(),
            id,
            true,
        )
        .map(|_| ())
    }
    fn pointer(&self, id: &str, identity: (u64, u64)) -> Vec<u8> {
        let value = serde_json::json!({"id": id, "project": self.project, "identity": identity});
        serde_json::to_vec(&value).unwrap()
    }
    fn state(&self) -> PathBuf {
        self.seiri()
            .join("projects")
            .join(&self.project)
            .join("activation-state.json")
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        assert_eq!(
            self.root.parent(),
            Some(std::env::temp_dir().canonicalize().unwrap().as_path())
        );
        assert!(self
            .root
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("seiri-project-apply-"));
        fs::remove_dir_all(&self.root).unwrap();
    }
}

/// The same file ID that the core reads from the open folder handle.
fn identity(folder: &Path) -> (u64, u64) {
    use cap_fs_ext::MetadataExt;
    let dir = cap_std::fs::Dir::open_ambient_dir(folder, cap_std::ambient_authority()).unwrap();
    let metadata = dir.dir_metadata().unwrap();
    (metadata.dev(), metadata.ino())
}

fn manifest_version(seiri: &Path, id: &str) -> u64 {
    let path = seiri
        .join("backups")
        .join(id)
        .join("activation/manifest.json");
    let value: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    value["version"].as_u64().unwrap()
}

#[test]
fn activates_into_the_project_and_undoes_back_to_nothing() {
    let f = Fixture::new();
    f.profile(
        "dev",
        "skills=['sample']\nagents=['helper']\ncommands=['check']\ninstructions='notes'\n[settings.claude]\nmodel='sonnet'",
    );
    f.library("skills/sample/SKILL.md", "# Sample");
    f.library("agents/helper.md", "helper");
    f.library("commands/check.md", "check");
    f.library("instructions/notes.md", "notes");
    let draft = f.draft("dev");
    let targets: Vec<_> = draft
        .view
        .changes
        .iter()
        .map(|change| (change.target.as_str(), change.action))
        .collect();
    assert_eq!(
        &targets[..4],
        [
            (".claude/", "create folder"),
            (".claude/skills/", "create folder"),
            (".claude/agents/", "create folder"),
            (".claude/commands/", "create folder"),
        ]
    );
    assert!(targets
        .iter()
        .any(|(target, _)| *target == "CLAUDE.local.md"));
    let id = f.apply("dev");
    assert_eq!(manifest_version(&f.seiri(), &id), 6);
    assert_eq!(fs::read(f.app().join("CLAUDE.local.md")).unwrap(), b"notes");
    assert_eq!(
        fs::read(f.app().join(".claude/skills/sample/SKILL.md")).unwrap(),
        b"# Sample"
    );
    assert!(f.app().join(".claude/agents/helper.md").is_file());
    assert!(f.app().join(".claude/commands/check.md").is_file());
    let settings: serde_json::Value =
        serde_json::from_slice(&fs::read(f.app().join(".claude/settings.local.json")).unwrap())
            .unwrap();
    assert_eq!(settings["model"], "sonnet");
    assert!(f.state().is_file());
    assert!(!f.seiri().join("activation-state.json").exists());
    assert!(!f.claude().join("CLAUDE.md").exists());
    assert_eq!(
        f.store().relink(&f.project, &f.app()),
        Err(StoreError::ProjectActive)
    );

    f.undo(&id).unwrap();
    assert!(!f.state().exists());
    assert!(!f.app().join("CLAUDE.local.md").exists());
    assert!(!f.app().join(".claude/skills/sample/SKILL.md").exists());
    assert!(!f.app().join(".claude/settings.local.json").exists());
}

#[test]
fn takes_over_personal_files_and_restores_them() {
    let f = Fixture::new();
    f.profile(
        "dev",
        "instructions='notes'\n[settings.claude]\nmodel='sonnet'",
    );
    f.library("instructions/notes.md", "notes");
    f.file(&f.app().join("CLAUDE.local.md"), "mine\r\n");
    let local = "{\r\n  \"model\": \"opus\",\r\n  \"permissions\": {\"allow\": []}\r\n}\r\n";
    f.file(&f.app().join(".claude/settings.local.json"), local);
    let id = f.apply("dev");
    assert_eq!(fs::read(f.app().join("CLAUDE.local.md")).unwrap(), b"notes");
    let value: serde_json::Value =
        serde_json::from_slice(&fs::read(f.app().join(".claude/settings.local.json")).unwrap())
            .unwrap();
    assert_eq!(value["model"], "sonnet");
    assert!(value["permissions"]["allow"].is_array());
    f.undo(&id).unwrap();
    assert_eq!(
        fs::read(f.app().join("CLAUDE.local.md")).unwrap(),
        b"mine\r\n"
    );
    assert_eq!(
        fs::read(f.app().join(".claude/settings.local.json")).unwrap(),
        local.as_bytes()
    );
}

#[test]
fn existing_team_items_block_and_name_the_item() {
    let f = Fixture::new();
    f.profile("dev", "skills=['sample']\ncommands=['check']");
    f.library("skills/sample/SKILL.md", "# Sample");
    f.library("commands/check.md", "check");
    f.file(&f.app().join(".claude/skills/sample/other.md"), "team");
    f.file(&f.app().join(".claude/commands/check.md"), "team");
    let draft = f.draft("dev");
    assert!(draft.plan.is_none());
    assert_eq!(
        draft.view.blockers[0],
        ActivationError::ProjectItem.to_string()
    );
    let blockers = draft.view.blockers.join("\n");
    assert!(blockers.contains("Skill sample") && blockers.contains("Command check"));
    assert!(draft.view.changes.is_empty());
    assert_eq!(
        fs::read(f.app().join(".claude/commands/check.md")).unwrap(),
        b"team"
    );
}

#[test]
fn a_secret_in_copied_content_blocks_without_showing_it() {
    let f = Fixture::new();
    f.profile("dev", "commands=['check']");
    let token = format!("ghp_{}", "a1B2".repeat(9));
    f.library("commands/check.md", format!("use {token}\n"));
    let draft = f.draft("dev");
    assert!(draft.plan.is_none());
    let shown = serde_json::to_string(&draft.view).unwrap();
    assert!(!shown.contains(&token) && !shown.contains("a1B2"));
    assert!(shown.contains("Command check"));
    assert_eq!(draft.view.blockers[0], ActivationError::Secret.to_string());
    assert!(!f.app().join(".claude").exists());
}

#[test]
fn project_mcp_servers_block_for_now() {
    let f = Fixture::new();
    f.profile("dev", "mcp=['server']");
    let draft = f.draft("dev");
    assert!(draft.plan.is_none());
    assert_eq!(
        draft.view.blockers[0],
        ActivationError::ProjectMcp.to_string()
    );
}

#[test]
fn a_replaced_project_folder_fails_the_apply_without_writes() {
    let f = Fixture::new();
    f.profile("dev", "commands=['check']");
    f.library("commands/check.md", "check");
    let draft = f.draft("dev");
    let plan = draft.plan.unwrap();
    fs::rename(f.app(), f.root.join("work/moved")).unwrap();
    fs::create_dir(f.app()).unwrap();
    assert_eq!(
        plan.apply_project(&f.store(), &f.seiri(), &f.claude(), true)
            .map(|_| ()),
        Err(ActivationError::Conflict)
    );
    assert!(!f.app().join(".claude").exists());
    assert!(!f.root.join("work/moved/.claude").exists());
    assert!(!f.state().exists());
}

#[test]
fn an_unknown_project_is_unavailable() {
    let f = Fixture::new();
    let draft = activation_apply::prepare_project(
        &f.store(),
        &"0".repeat(32),
        &f.seiri(),
        &f.claude(),
        "dev",
    );
    assert_eq!(
        draft.view.blockers,
        vec![ActivationError::ProjectUnavailable.to_string()]
    );
}

#[test]
fn pending_project_record_blocks_all_scopes_and_recovers_with_cleanup() {
    let f = Fixture::new();
    f.profile("dev", "commands=['check']");
    f.library("commands/check.md", "check");
    let id = f.apply("dev");
    let leftover = f.app().join(".claude/commands/.seiri-1-2-3.tmp");
    f.file(&leftover, "partial");
    let foreign = f.app().join(".claude/commands/.seiri-notes.tmp");
    f.file(&foreign, "keep");
    f.file(
        &f.seiri().join("activation-pending.json"),
        f.pointer(&id, identity(&f.app())),
    );
    assert!(f.draft("dev").view.recovery_required);
    let global = activation_apply::prepare(
        &seiri_core::profile_store::ProfileStore::new(f.seiri()),
        &f.seiri(),
        &f.claude(),
        "dev",
    );
    assert!(global.view.recovery_required && global.plan.is_none());
    assert_eq!(
        f.store().relink(&f.project, &f.app()),
        Err(StoreError::ProjectActive)
    );

    activation_apply::recover(&f.seiri(), &f.claude(), true).unwrap();
    assert!(!f.seiri().join("activation-pending.json").exists());
    assert!(!leftover.exists());
    assert!(foreign.is_file());
    assert_eq!(
        fs::read(f.app().join(".claude/commands/check.md")).unwrap(),
        b"check"
    );
    assert!(f.draft("dev").plan.is_some());
}

#[test]
fn global_undo_never_touches_a_project_transaction() {
    let f = Fixture::new();
    f.profile("dev", "commands=['check']");
    f.library("commands/check.md", "check");
    let id = f.apply("dev");
    assert!(activation_apply::undo(&f.seiri(), &f.claude(), &id, true).is_err());
    assert!(f.app().join(".claude/commands/check.md").is_file());
    assert!(f.state().is_file());
}

#[test]
fn recovery_refuses_a_folder_that_replaced_the_project() {
    let f = Fixture::new();
    f.profile("dev", "instructions='notes'");
    f.library("instructions/notes.md", "notes");
    let id = f.apply("dev");
    let old = identity(&f.app());
    fs::rename(f.app(), f.root.join("work/moved")).unwrap();
    fs::create_dir(f.app()).unwrap();
    f.store().relink(&f.project, &f.app()).unwrap_err();
    f.file(
        &f.seiri().join("activation-pending.json"),
        f.pointer(&id, old),
    );
    assert_eq!(
        activation_apply::recover(&f.seiri(), &f.claude(), true),
        Err(ActivationError::RecoveryRequired)
    );
    assert!(!f.app().join("CLAUDE.local.md").exists());
    assert!(f.seiri().join("activation-pending.json").is_file());
}
