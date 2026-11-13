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
fn project_mcp_servers_block_without_a_resolvable_server_or_a_supported_system() {
    let f = Fixture::new();
    f.profile("dev", "mcp=['server']");
    let draft = f.draft("dev");
    assert!(draft.plan.is_none());
    // The server is not in the library; project MCP is verified on Windows only.
    let expected = if cfg!(windows) {
        ActivationError::McpUnavailable
    } else {
        ActivationError::ProjectMcpOs
    };
    assert_eq!(draft.view.blockers[0], expected.to_string());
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
    let (start, process) = id.split_once('-').unwrap();
    let process = process.split('-').next().unwrap();
    let later = start.parse::<u128>().unwrap() + 1;
    let leftover = f
        .app()
        .join(format!(".claude/commands/.seiri-{later}-{process}-999.tmp"));
    f.file(&leftover, "partial");
    let foreign = f.app().join(".claude/commands/.seiri-notes.tmp");
    f.file(&foreign, "keep");
    let committed = f.app().join(".claude/commands/.seiri-1-2-3.tmp");
    f.file(&committed, "team");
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
    assert!(foreign.is_file() && committed.is_file());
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

fn backup_records(seiri: &Path) -> usize {
    fs::read_dir(seiri.join("backups")).map_or(0, |entries| entries.count())
}

#[test]
fn release_frees_an_active_project_whose_folder_is_gone() {
    let f = Fixture::new();
    f.profile("dev", "commands=['check']");
    f.library("commands/check.md", "check");
    let id = f.apply("dev");
    fs::rename(f.app(), f.root.join("work/moved")).unwrap();
    assert_eq!(f.undo(&id), Err(ActivationError::ProjectUnavailable));
    assert_eq!(
        activation_apply::release_project(&f.seiri(), &f.claude(), &f.project, false),
        Err(ActivationError::Acknowledge)
    );
    let records = backup_records(&f.seiri());
    activation_apply::release_project(&f.seiri(), &f.claude(), &f.project, true).unwrap();
    assert!(!f.state().exists());
    assert_eq!(backup_records(&f.seiri()), records + 1);
    assert!(f
        .root
        .join("work/moved/.claude/commands/check.md")
        .is_file());
    f.store()
        .relink(&f.project, &f.root.join("work/moved"))
        .unwrap();
    let draft = f.draft("dev");
    assert_eq!(
        draft.view.blockers[0],
        ActivationError::ProjectItem.to_string()
    );
}

#[test]
fn release_clears_a_pending_record_that_recovery_refuses() {
    let f = Fixture::new();
    f.profile("dev", "instructions='notes'");
    f.library("instructions/notes.md", "notes");
    let id = f.apply("dev");
    let record = f.seiri().join("backups").join(&id).join("activation");
    fs::remove_file(record.join("completed")).unwrap();
    let old = identity(&f.app());
    fs::rename(f.app(), f.root.join("work/moved")).unwrap();
    fs::create_dir(f.app()).unwrap();
    f.file(
        &f.seiri().join("activation-pending.json"),
        f.pointer(&id, old),
    );
    assert_eq!(
        activation_apply::recover(&f.seiri(), &f.claude(), true),
        Err(ActivationError::RecoveryRequired)
    );
    activation_apply::release_project(&f.seiri(), &f.claude(), &f.project, true).unwrap();
    assert!(!f.seiri().join("activation-pending.json").exists());
    assert!(record.join("released").is_file());
    assert!(!f.state().exists());
    assert!(!f.app().join("CLAUDE.local.md").exists());
    assert!(f.root.join("work/moved/CLAUDE.local.md").is_file());
    f.store().unregister(&f.project).unwrap();
}

#[test]
fn release_never_clears_a_record_of_another_scope() {
    let f = Fixture::new();
    f.file(
        &f.seiri().join("activation-pending.json"),
        serde_json::to_vec(&serde_json::json!({"id": "1-2-3"})).unwrap(),
    );
    assert_eq!(
        activation_apply::release_project(&f.seiri(), &f.claude(), &f.project, true),
        Err(ActivationError::RecoveryRequired)
    );
    assert!(f.seiri().join("activation-pending.json").is_file());
}

fn records(seiri: &Path) -> Vec<String> {
    fs::read_dir(seiri.join("backups"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

/// Releases the project and returns the id of the record that moved the state.
fn release(f: &Fixture) -> String {
    let before = records(&f.seiri());
    activation_apply::release_project(&f.seiri(), &f.claude(), &f.project, true).unwrap();
    let added: Vec<_> = records(&f.seiri())
        .into_iter()
        .filter(|id| !before.contains(id))
        .collect();
    assert_eq!(added.len(), 1);
    added[0].clone()
}

#[test]
fn release_resolves_a_crash_inside_its_own_transaction() {
    for completed in [false, true] {
        let f = Fixture::new();
        f.profile("dev", "commands=['check']");
        f.library("commands/check.md", "check");
        f.apply("dev");
        let id = release(&f);
        let record = f.seiri().join("backups").join(&id).join("activation");
        if !completed {
            fs::remove_file(record.join("completed")).unwrap();
        }
        f.file(
            &f.seiri().join("activation-pending.json"),
            f.pointer(&id, (0, 0)),
        );
        assert_eq!(
            activation_apply::recover(&f.seiri(), &f.claude(), true),
            Err(ActivationError::RecoveryRequired)
        );
        activation_apply::release_project(&f.seiri(), &f.claude(), &f.project, true).unwrap();
        assert!(!f.seiri().join("activation-pending.json").exists());
        assert!(!f.state().exists());
        assert_eq!(record.join("released").is_file(), !completed);
        assert!(f.app().join(".claude/commands/check.md").is_file());
    }
}

#[test]
fn a_release_is_final_and_keeps_the_project_files() {
    let f = Fixture::new();
    f.profile("dev", "commands=['check']");
    f.library("commands/check.md", "check");
    let activation = f.apply("dev");
    let released = release(&f);
    assert_eq!(f.undo(&released), Err(ActivationError::Conflict));
    assert_eq!(f.undo(&activation), Err(ActivationError::Conflict));
    assert!(!f.state().exists());
    assert!(f.app().join(".claude/commands/check.md").is_file());
}

#[test]
fn a_hard_linked_personal_file_blocks_the_plan() {
    let f = Fixture::new();
    f.profile(
        "dev",
        "[settings.claude]
model='sonnet'",
    );
    let outside = f.root.join("work/outside.json");
    f.file(&outside, "{}");
    fs::create_dir_all(f.app().join(".claude")).unwrap();
    fs::hard_link(&outside, f.app().join(".claude/settings.local.json")).unwrap();
    let draft = f.draft("dev");
    assert!(draft.plan.is_none() && !draft.view.blockers.is_empty());
    assert_eq!(fs::read(&outside).unwrap(), b"{}");
}

#[cfg(windows)]
fn link(link: &Path, target: &Path) {
    use std::os::windows::process::CommandExt;
    // cmd's mklink is required to create this synthetic junction, never for file removal.
    let output = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .creation_flags(0x08000000)
        .output()
        .unwrap();
    assert!(output.status.success());
}

#[cfg(unix)]
fn link(link: &Path, target: &Path) {
    std::os::unix::fs::symlink(target, link).unwrap();
}

#[cfg(any(unix, windows))]
#[test]
fn a_linked_claude_folder_blocks_the_plan() {
    let f = Fixture::new();
    f.profile(
        "dev",
        "commands=['check']
instructions='notes'",
    );
    f.library("commands/check.md", "check");
    f.library("instructions/notes.md", "notes");
    let outside = f.root.join("work/outside");
    fs::create_dir_all(&outside).unwrap();
    link(&f.app().join(".claude"), &outside);
    let draft = f.draft("dev");
    assert!(draft.plan.is_none() && !draft.view.blockers.is_empty());
    assert!(fs::read_dir(&outside).unwrap().next().is_none());
    assert!(!f.app().join("CLAUDE.local.md").exists());
}

#[cfg(any(unix, windows))]
#[test]
fn a_folder_swapped_for_a_link_after_the_plan_gets_no_write() {
    let f = Fixture::new();
    f.profile("dev", "commands=['check']");
    f.library("commands/check.md", "check");
    let plan = f.draft("dev").plan.unwrap();
    let outside = f.root.join("work/outside");
    fs::create_dir_all(&outside).unwrap();
    fs::create_dir_all(f.app().join(".claude")).unwrap();
    link(&f.app().join(".claude/commands"), &outside);
    assert!(plan
        .apply_project(&f.store(), &f.seiri(), &f.claude(), true)
        .is_err());
    assert!(fs::read_dir(&outside).unwrap().next().is_none());
    assert!(!f.claude().join("commands").exists());
    assert!(!f.state().exists());
    assert!(!f.seiri().join("activation-pending.json").exists());
}

#[test]
fn the_preview_warns_about_shadowing_and_still_plans() {
    let f = Fixture::new();
    f.profile("dev", "skills=['review']\nagents=['tester']");
    f.library("skills/review/SKILL.md", "---\nname: review\n---\nreview");
    f.library("agents/tester.md", "---\nname: tester\n---\ntest");
    f.file(&f.claude().join("skills/review/SKILL.md"), "personal");
    f.file(&f.claude().join("agents/tester.md"), "personal");
    let draft = f.draft("dev");
    assert!(draft.view.blockers.is_empty(), "{:?}", draft.view.blockers);
    assert!(draft.plan.is_some());
    assert_eq!(draft.view.shadowing.len(), 2, "{:?}", draft.view.shadowing);
    assert!(draft.view.shadowing[0].contains("`review`"));
    assert!(draft.view.shadowing[1].contains("`tester`"));
}

#[test]
fn active_profile_and_pending_scope_are_read_per_scope() {
    let f = Fixture::new();
    let read = |project: Option<&str>| {
        activation_apply::active_profile(&f.seiri(), &f.claude(), project).unwrap()
    };
    assert_eq!(read(Some(&f.project)), None);
    assert_eq!(read(None), None);
    f.profile("dev", "commands=['check']");
    f.library("commands/check.md", "check");
    let id = f.apply("dev");
    assert_eq!(read(Some(&f.project)).as_deref(), Some("dev"));
    assert_eq!(read(None), None);
    assert_eq!(
        activation_apply::active_profile(&f.seiri(), &f.claude(), Some("../x")),
        Err(ActivationError::Unavailable)
    );
    assert_eq!(
        activation_apply::pending_scope(&f.seiri(), &f.claude()),
        Ok(None)
    );
    f.file(
        &f.seiri().join("activation-pending.json"),
        f.pointer(&id, identity(&f.app())),
    );
    assert_eq!(
        activation_apply::pending_scope(&f.seiri(), &f.claude()),
        Ok(Some(Some(f.project.clone())))
    );
}
