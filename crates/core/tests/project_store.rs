//! All file I/O stays in synthetic temporary roots.
use seiri_core::{
    profile_store::{ProfileStore, StoreError},
    profiles::{AgentId, Scope},
    project_store::ProjectStore,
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
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "seiri-projects-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("home/.claude/skills")).unwrap();
        fs::create_dir_all(root.join("work")).unwrap();
        Self(root)
    }
    fn home(&self) -> PathBuf {
        self.0.join("home")
    }
    fn seiri(&self) -> PathBuf {
        self.home().join(".seiri")
    }
    fn store(&self) -> ProjectStore {
        ProjectStore::new(self.seiri(), self.home())
    }
    fn folder(&self, name: &str) -> PathBuf {
        let path = self.0.join("work").join(name);
        fs::create_dir_all(&path).unwrap();
        path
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
            .starts_with("seiri-projects-"));
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn backup_files(seiri: &Path, id: &str) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(seiri.join("backups")) else {
        return Vec::new();
    };
    entries
        .map(|entry| entry.unwrap().path().join("projects").join(id))
        .filter(|path| path.exists())
        .collect()
}

#[test]
fn project_target_edit_rejects_other_agents_without_writing() {
    let fixture = Fixture::new();
    let project = fixture.store().register(&fixture.folder("app")).unwrap();
    let profiles = fixture.store().profiles(&project.id).unwrap();
    profiles.create("dev").unwrap();
    let before = profiles.load("dev").unwrap();
    let references = before.summary().references();
    for targets in [
        &[AgentId::Codex][..],
        &[AgentId::Claude, AgentId::Codex],
        &[AgentId::Antigravity],
    ] {
        assert!(matches!(
            profiles.save_edit(
                "dev",
                &references,
                &references,
                Some((&[AgentId::Claude], targets))
            ),
            Err(StoreError::InvalidProfile)
        ));
        assert_eq!(profiles.load("dev").unwrap().to_toml(), before.to_toml());
    }
    assert!(backup_files(&fixture.seiri(), &project.id).is_empty());
}

#[test]
fn register_lists_the_project_and_keeps_its_profiles_apart() {
    let fixture = Fixture::new();
    assert!(fixture.store().list().unwrap().projects.is_empty());
    assert!(!fixture.seiri().exists());

    let project = fixture.store().register(&fixture.folder("app")).unwrap();
    assert_eq!(project.id.len(), 32);
    assert_eq!(project.name, "app");
    assert!(project.available);
    assert!(!fixture.0.join("work/app").read_dir().unwrap().any(|_| true));
    assert_eq!(
        fixture.store().list().unwrap().projects,
        vec![project.clone()]
    );

    let profiles = fixture.store().profiles(&project.id).unwrap();
    let created = profiles.create("dev").unwrap();
    assert_eq!(created.scope, Scope::Project);
    assert!(fixture
        .seiri()
        .join("projects")
        .join(&project.id)
        .join("profiles/dev.toml")
        .is_file());
    assert_eq!(profiles.list().unwrap().profiles, vec![created]);
    assert!(ProfileStore::new(fixture.seiri())
        .list()
        .unwrap()
        .profiles
        .is_empty());

    profiles.rename("dev", "main").unwrap();
    assert_eq!(backup_files(&fixture.seiri(), &project.id).len(), 1);
}

#[test]
fn one_folder_has_one_registration() {
    let fixture = Fixture::new();
    let folder = fixture.folder("app");
    fixture.store().register(&folder).unwrap();
    assert_eq!(
        fixture.store().register(&folder),
        Err(StoreError::ProjectRegistered)
    );
    #[cfg(any(windows, target_os = "macos"))]
    assert_eq!(
        fixture
            .store()
            .register(&fixture.0.join("work").join("APP")),
        Err(StoreError::ProjectRegistered)
    );
    assert_eq!(fixture.store().list().unwrap().projects.len(), 1);
}

#[test]
fn protected_missing_relative_and_file_paths_are_rejected() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.seiri().join("projects")).unwrap();
    for folder in [
        fixture.home(),
        fixture.home().join(".claude"),
        fixture.home().join(".claude/skills"),
        fixture.seiri(),
        fixture.seiri().join("projects"),
    ] {
        assert_eq!(
            fixture.store().register(&folder),
            Err(StoreError::ProtectedFolder),
            "{folder:?}"
        );
    }
    assert_eq!(
        fixture.store().register(Path::new("work/app")),
        Err(StoreError::UnsafePath)
    );
    assert_eq!(
        fixture.store().register(&fixture.0.join("work/missing")),
        Err(StoreError::NotFound)
    );
    let file = fixture.0.join("work/file.txt");
    fs::write(&file, b"x").unwrap();
    assert_eq!(fixture.store().register(&file), Err(StoreError::UnsafePath));
    assert!(fixture.store().list().unwrap().projects.is_empty());
}

#[cfg(unix)]
#[test]
fn rejects_a_linked_folder_and_a_claude_link_to_the_claude_root() {
    use std::os::unix::fs::symlink;
    let fixture = Fixture::new();
    let link = fixture.0.join("work/link");
    symlink(fixture.folder("app"), &link).unwrap();
    assert_eq!(fixture.store().register(&link), Err(StoreError::UnsafePath));
    let hostile = fixture.folder("hostile");
    symlink(fixture.home().join(".claude"), hostile.join(".claude")).unwrap();
    assert_eq!(
        fixture.store().register(&hostile),
        Err(StoreError::ProtectedFolder)
    );
}

#[cfg(windows)]
fn junction(link: &Path, target: &Path) {
    use std::os::windows::process::CommandExt;
    // cmd's mklink is required to create this synthetic junction, never for file removal.
    let status = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .creation_flags(0x08000000)
        .output()
        .unwrap();
    assert!(status.status.success());
}

#[cfg(windows)]
#[test]
fn rejects_a_junctioned_folder_and_a_claude_junction_to_the_claude_root() {
    let fixture = Fixture::new();
    let link = fixture.0.join("work/link");
    junction(&link, &fixture.folder("app"));
    assert_eq!(fixture.store().register(&link), Err(StoreError::UnsafePath));
    let hostile = fixture.folder("hostile");
    junction(&hostile.join(".claude"), &fixture.home().join(".claude"));
    assert_eq!(
        fixture.store().register(&hostile),
        Err(StoreError::ProtectedFolder)
    );
}

#[test]
fn relink_follows_a_moved_folder_and_keeps_a_backup() {
    let fixture = Fixture::new();
    let project = fixture.store().register(&fixture.folder("old")).unwrap();
    fixture
        .store()
        .profiles(&project.id)
        .unwrap()
        .create("dev")
        .unwrap();
    fs::rename(fixture.0.join("work/old"), fixture.0.join("work/new")).unwrap();
    assert!(!fixture.store().list().unwrap().projects[0].available);

    let moved = fixture
        .store()
        .relink(&project.id, &fixture.0.join("work/new"))
        .unwrap();
    assert_eq!(
        (moved.id.as_str(), moved.name.as_str()),
        (project.id.as_str(), "new")
    );
    assert!(moved.available);
    assert_eq!(fixture.store().list().unwrap().projects, vec![moved]);
    let backups = backup_files(&fixture.seiri(), &project.id);
    assert_eq!(backups.len(), 1);
    assert!(backups[0].join("project.json").is_file());
    assert_eq!(
        fixture
            .store()
            .profiles(&project.id)
            .unwrap()
            .list()
            .unwrap()
            .profiles
            .len(),
        1
    );
}

#[test]
fn an_active_project_blocks_relink_and_removal() {
    let fixture = Fixture::new();
    let project = fixture.store().register(&fixture.folder("app")).unwrap();
    let state = fixture
        .seiri()
        .join("projects")
        .join(&project.id)
        .join("activation-state.json");
    fs::write(&state, b"{}").unwrap();
    assert_eq!(
        fixture
            .store()
            .relink(&project.id, &fixture.folder("other")),
        Err(StoreError::ProjectActive)
    );
    assert_eq!(
        fixture.store().unregister(&project.id),
        Err(StoreError::ProjectActive)
    );
    assert!(backup_files(&fixture.seiri(), &project.id).is_empty());
}

#[test]
fn unregister_moves_the_project_into_a_backup() {
    let fixture = Fixture::new();
    let folder = fixture.folder("app");
    let project = fixture.store().register(&folder).unwrap();
    fixture
        .store()
        .profiles(&project.id)
        .unwrap()
        .create("dev")
        .unwrap();
    fixture.store().unregister(&project.id).unwrap();
    assert!(fixture.store().list().unwrap().projects.is_empty());
    assert!(matches!(
        fixture.store().profiles(&project.id),
        Err(StoreError::NotFound)
    ));
    let backups = backup_files(&fixture.seiri(), &project.id);
    assert_eq!(backups.len(), 1);
    assert!(backups[0].join("profiles/dev.toml").is_file());
    assert!(folder.is_dir());
    fixture.store().register(&folder).unwrap();
}

#[test]
fn invalid_ids_and_records_are_not_projects() {
    let fixture = Fixture::new();
    let project = fixture.store().register(&fixture.folder("app")).unwrap();
    for id in ["", "..", "projects", &project.id.to_uppercase()] {
        assert!(matches!(
            fixture.store().profiles(id),
            Err(StoreError::NotFound)
        ));
    }
    let record = fixture
        .seiri()
        .join("projects")
        .join(&project.id)
        .join("project.json");
    let text = fs::read_to_string(&record).unwrap();
    fs::write(
        &record,
        text.replace("\"version\"", "\"extra\": 1, \"version\""),
    )
    .unwrap();
    let listing = fixture.store().list().unwrap();
    assert!(listing.projects.is_empty());
    assert_eq!(listing.skipped, 1);
}

#[cfg(any(unix, windows))]
#[test]
fn a_linked_claude_root_still_protects_its_target() {
    let fixture = Fixture::new();
    let real = fixture.0.join("dotfiles/claude");
    fs::create_dir_all(real.join("skills")).unwrap();
    fs::remove_dir_all(fixture.home().join(".claude")).unwrap();
    #[cfg(unix)]
    let link = |link: &Path, target: &Path| std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    let link = |link: &Path, target: &Path| junction(link, target);
    link(&fixture.home().join(".claude"), &real);
    for folder in [real.clone(), real.join("skills")] {
        assert_eq!(
            fixture.store().register(&folder),
            Err(StoreError::ProtectedFolder),
            "{folder:?}"
        );
    }
    let hostile = fixture.folder("hostile");
    link(&hostile.join(".claude"), &fixture.home());
    assert_eq!(
        fixture.store().register(&hostile),
        Err(StoreError::ProtectedFolder)
    );
}

#[test]
fn the_entry_limit_blocks_registration_but_not_the_listing() {
    let fixture = Fixture::new();
    let projects = fixture.seiri().join("projects");
    for index in 0..512 {
        fs::create_dir_all(projects.join(format!("junk-{index}"))).unwrap();
    }
    assert_eq!(
        fixture.store().register(&fixture.folder("app")),
        Err(StoreError::Limit)
    );
    let listing = fixture.store().list().unwrap();
    assert!(listing.projects.is_empty());
    assert_eq!(listing.skipped, 512);
}
