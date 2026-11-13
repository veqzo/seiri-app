//! Skill link activation (ADR 0024) on synthetic roots only.
use seiri_core::{
    activation_apply::{self, SkillMode},
    profile_store::ProfileStore,
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static ID: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "seiri-link-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        fs::create_dir(path.join("seiri")).unwrap();
        fs::create_dir(path.join("claude")).unwrap();
        Self(path)
    }
    fn file(&self, relative: &str, bytes: impl AsRef<[u8]>) {
        let path = self.0.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    fn profile(&self, name: &str, fields: &str) {
        self.file(
            &format!("seiri/profiles/{name}.toml"),
            format!("name='{name}'\nscope='global'\ntargets=['claude']\n{fields}"),
        );
    }
    fn skill(&self, body: &str) {
        self.file(
            "seiri/library/skills/demo/SKILL.md",
            format!("---\nname: demo\ndescription: d\n---\n{body}\n"),
        );
        self.file("seiri/library/skills/demo/ref/notes.txt", "notes\n");
    }
    fn store(&self) -> ProfileStore {
        ProfileStore::new(self.0.join("seiri"))
    }
    fn draft(&self, name: &str, mode: SkillMode) -> activation_apply::Draft {
        activation_apply::prepare_with(
            &self.store(),
            &self.0.join("seiri"),
            &self.0.join("claude"),
            name,
            mode,
        )
    }
    fn apply(&self, name: &str, mode: SkillMode) -> String {
        let draft = self.draft(name, mode);
        assert!(draft.view.blockers.is_empty(), "{:?}", draft.view.blockers);
        draft
            .plan
            .unwrap()
            .apply(
                &self.store(),
                &self.0.join("seiri"),
                &self.0.join("claude"),
                true,
            )
            .unwrap()
            .id
    }
    fn undo(&self, id: &str) {
        activation_apply::undo(&self.0.join("seiri"), &self.0.join("claude"), id, true).unwrap();
    }
    fn link(&self) -> PathBuf {
        self.0.join("claude/skills/demo")
    }
    /// The snapshot id the link points to, or `None` when it is not a link.
    fn linked_id(&self) -> Option<String> {
        if !fs::symlink_metadata(self.link())
            .ok()?
            .file_type()
            .is_symlink()
        {
            return None;
        }
        let target = fs::read_link(self.link()).unwrap();
        let parts: Vec<_> = target
            .iter()
            .map(|part| part.to_string_lossy().into_owned())
            .collect();
        assert_eq!(&parts[parts.len() - 2..], ["skills", "demo"]);
        Some(parts[parts.len() - 3].clone())
    }
    fn snapshot(&self, id: &str) -> PathBuf {
        self.0.join("seiri/active").join(id).join("skills/demo")
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        assert!(self
            .0
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("seiri-link-"));
        // Remove the link first so that cleanup never follows it.
        if fs::symlink_metadata(self.link()).is_ok_and(|m| m.file_type().is_symlink()) {
            remove_link(&self.link());
        }
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn remove_link(path: &Path) {
    #[cfg(windows)]
    fs::remove_dir(path).unwrap();
    #[cfg(not(windows))]
    fs::remove_file(path).unwrap();
}

#[test]
fn link_mode_links_to_a_read_only_snapshot_and_reuses_it_when_unchanged() {
    let f = Fixture::new();
    f.profile("a", "skills=['demo']");
    f.skill("v1");
    let draft = f.draft("a", SkillMode::Link);
    let targets: Vec<_> = draft
        .view
        .changes
        .iter()
        .map(|c| c.target.as_str())
        .collect();
    assert!(
        targets.contains(&"~/.claude/skills/demo/ (link)"),
        "{targets:?}"
    );
    let first = f.apply("a", SkillMode::Link);
    assert_eq!(f.linked_id().as_deref(), Some(first.as_str()));
    assert!(fs::read_to_string(f.link().join("SKILL.md"))
        .unwrap()
        .contains("v1"));
    assert_eq!(
        fs::read(f.link().join("ref/notes.txt")).unwrap(),
        b"notes\n"
    );
    let snapshot = f.snapshot(&first).join("SKILL.md");
    assert!(fs::metadata(snapshot).unwrap().permissions().readonly());
    // Unchanged content: the preview is not blocked and the snapshot is reused.
    f.apply("a", SkillMode::Link);
    assert_eq!(f.linked_id().as_deref(), Some(first.as_str()));
}

#[test]
fn a_linked_skill_stays_linked_in_copy_mode_and_changed_content_gets_a_new_snapshot() {
    let f = Fixture::new();
    f.profile("a", "skills=['demo']");
    f.skill("v1");
    let first = f.apply("a", SkillMode::Link);
    f.skill("v2");
    let second = f.apply("a", SkillMode::Copy);
    assert_eq!(f.linked_id().as_deref(), Some(second.as_str()));
    assert!(fs::read_to_string(f.link().join("SKILL.md"))
        .unwrap()
        .contains("v2"));
    assert!(fs::read_to_string(f.snapshot(&first).join("SKILL.md"))
        .unwrap()
        .contains("v1"));
    f.undo(&second);
    assert_eq!(f.linked_id().as_deref(), Some(first.as_str()));
}

#[test]
fn undo_and_deselection_remove_the_link_but_keep_the_snapshot() {
    let f = Fixture::new();
    f.profile("a", "skills=['demo']");
    f.profile("empty", "");
    f.skill("v1");
    let first = f.apply("a", SkillMode::Link);
    f.undo(&first);
    assert!(fs::symlink_metadata(f.link()).is_err());
    assert!(f.snapshot(&first).join("SKILL.md").is_file());
    let second = f.apply("a", SkillMode::Link);
    f.apply("empty", SkillMode::Link);
    assert!(fs::symlink_metadata(f.link()).is_err());
    assert!(f.snapshot(&second).join("SKILL.md").is_file());
}

#[test]
fn a_foreign_folder_falls_back_to_copy_and_keeps_its_files() {
    let f = Fixture::new();
    f.profile("a", "skills=['demo']");
    f.skill("v1");
    f.file("claude/skills/demo/extra.txt", "mine\n");
    f.apply("a", SkillMode::Link);
    assert_eq!(f.linked_id(), None);
    assert!(fs::read_to_string(f.link().join("SKILL.md"))
        .unwrap()
        .contains("v1"));
    assert_eq!(fs::read(f.link().join("extra.txt")).unwrap(), b"mine\n");
    assert!(!f.0.join("seiri/active").exists());
}

#[test]
fn a_copied_skill_stays_copied_in_link_mode() {
    let f = Fixture::new();
    f.profile("a", "skills=['demo']");
    f.skill("v1");
    f.apply("a", SkillMode::Copy);
    f.skill("v2");
    f.apply("a", SkillMode::Link);
    assert_eq!(f.linked_id(), None);
    assert!(fs::read_to_string(f.link().join("SKILL.md"))
        .unwrap()
        .contains("v2"));
}

#[test]
fn a_replaced_link_blocks_the_next_plan() {
    let f = Fixture::new();
    f.profile("a", "skills=['demo']");
    f.skill("v1");
    f.apply("a", SkillMode::Link);
    remove_link(&f.link());
    f.file("claude/skills/demo/SKILL.md", "foreign\n");
    let draft = f.draft("a", SkillMode::Link);
    assert!(!draft.view.blockers.is_empty() || draft.plan.is_none());
    assert_eq!(fs::read(f.link().join("SKILL.md")).unwrap(), b"foreign\n");
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
#[test]
fn default_mode_activates_a_new_skill_as_a_link() {
    assert_eq!(activation_apply::DEFAULT_SKILL_MODE, SkillMode::Link);
    let f = Fixture::new();
    f.skill("default link");
    f.profile("default", "skills=['demo']");
    let draft = activation_apply::prepare(
        &f.store(),
        &f.0.join("seiri"),
        &f.0.join("claude"),
        "default",
    );
    assert!(draft.view.blockers.is_empty(), "{:?}", draft.view.blockers);
    let record = draft
        .plan
        .unwrap()
        .apply(&f.store(), &f.0.join("seiri"), &f.0.join("claude"), true)
        .unwrap();
    assert_eq!(f.linked_id().as_deref(), Some(record.id.as_str()));
}
