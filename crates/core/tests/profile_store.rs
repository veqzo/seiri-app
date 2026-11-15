//! All file I/O stays in synthetic temporary roots.
use seiri_core::{
    profile_store::{ProfileStore, StoreError},
    profiles::{AgentId, MAX_PROFILE_BYTES},
};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static ID: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "seiri-profiles-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
    fn store(&self) -> ProfileStore {
        ProfileStore::new(self.0.join(".seiri"))
    }
    fn path(&self, relative: &str) -> PathBuf {
        let root = self.0.join(".seiri");
        if relative.is_empty() {
            root
        } else {
            root.join(relative)
        }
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
            .starts_with("seiri-profiles-"));
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn target_edits_are_atomic_checked_and_preserve_unrelated_content() {
    let fixture = Fixture::new();
    let store = fixture.store();
    store.create("backend").unwrap();
    let original = "# keep\nname = 'backend'\nscope = 'global'\ntargets = ['claude'] # targets\nskills = ['old']\n[settings.claude]\nforeign = 'keep'\n";
    fs::write(fixture.path("profiles/backend.toml"), original).unwrap();
    let expected = store.load("backend").unwrap().summary().references();
    let mut updated = expected.clone();
    updated.skills.clear();
    store
        .save_edit(
            "backend",
            &expected,
            &updated,
            Some((&[AgentId::Claude], &[AgentId::Claude, AgentId::Codex])),
        )
        .unwrap();
    let saved = store.load("backend").unwrap();
    assert_eq!(saved.summary().targets, [AgentId::Claude, AgentId::Codex]);
    assert!(saved.summary().skills.is_empty());
    assert!(saved.to_toml().contains("# targets") && saved.to_toml().contains("foreign = 'keep'"));
    let current = saved.to_toml();
    assert!(matches!(
        store.save_edit(
            "backend",
            &updated,
            &updated,
            Some((&[AgentId::Claude], &[AgentId::Codex]))
        ),
        Err(StoreError::Conflict)
    ));
    assert!(store
        .save_edit(
            "backend",
            &updated,
            &updated,
            Some((&[AgentId::Claude, AgentId::Codex], &[]))
        )
        .is_err());
    assert!(store
        .save_edit(
            "backend",
            &updated,
            &updated,
            Some((
                &[AgentId::Claude, AgentId::Codex],
                &[AgentId::Codex, AgentId::Codex]
            ))
        )
        .is_err());
    assert_eq!(store.load("backend").unwrap().to_toml(), current);
    let backup = fs::read_dir(fixture.path("backups"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path()
        .join("profiles/backend.toml");
    assert_eq!(fs::read(backup).unwrap(), original.as_bytes());
}

#[test]
fn missing_store_does_not_create_directories_and_create_survives_reopen() {
    let fixture = Fixture::new();
    assert!(fixture.store().list().unwrap().profiles.is_empty());
    assert!(!fixture.path("").exists());
    let created = fixture.store().create("backend").unwrap();
    assert_eq!(fixture.store().load("backend").unwrap().summary(), &created);
    assert_eq!(fixture.store().list().unwrap().profiles[0].name, "backend");
    assert!(!fixture.path("backups").exists());
}

#[test]
fn duplicate_and_rename_preserve_settings_comments_and_exact_backup_bytes() {
    let fixture = Fixture::new();
    fixture.store().create("backend").unwrap();
    let original = "# keep\r\nname = 'backend' # label\r\nscope = 'global'\r\ntargets = ['claude']\r\nskills = ['ktor']\r\n[settings.claude]\r\nforeign = { nested = [1, 2] }\r\n";
    fs::write(fixture.path("profiles/backend.toml"), original).unwrap();
    fixture.store().duplicate("backend", "copy").unwrap();
    assert_eq!(
        fs::read_to_string(fixture.path("profiles/backend.toml")).unwrap(),
        original
    );
    fixture.store().rename("backend", "renamed").unwrap();
    assert!(!fixture.path("profiles/backend.toml").exists());
    let renamed = fixture.store().load("renamed").unwrap().to_toml();
    assert!(renamed.contains("# label") && renamed.contains("foreign = { nested = [1, 2] }"));
    assert_eq!(
        fixture
            .store()
            .list()
            .unwrap()
            .profiles
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>(),
        ["copy", "renamed"]
    );
    let backups: Vec<_> = fs::read_dir(fixture.path("backups"))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(backups.len(), 1);
    assert_eq!(
        fs::read(backups[0].path().join("profiles/backend.toml")).unwrap(),
        original.as_bytes()
    );
    assert_eq!(
        fixture.store().load("copy").unwrap().summary().skills,
        ["ktor"]
    );
    assert!(fs::read_dir(fixture.path("profiles")).unwrap().all(|e| !e
        .unwrap()
        .file_name()
        .to_string_lossy()
        .ends_with(".tmp")));
}

#[test]
fn collision_and_backup_failure_leave_originals_intact() {
    let fixture = Fixture::new();
    fixture.store().create("one").unwrap();
    fixture.store().create("two").unwrap();
    let original = fixture.store().load("one").unwrap().to_toml();
    assert_eq!(fixture.store().create("one"), Err(StoreError::Exists));
    assert_eq!(
        fixture.store().duplicate("one", "two"),
        Err(StoreError::Exists)
    );
    assert_eq!(
        fixture.store().rename("one", "two"),
        Err(StoreError::Exists)
    );
    fs::write(fixture.path("backups"), "not a directory").unwrap();
    assert_eq!(
        fixture.store().rename("one", "three"),
        Err(StoreError::UnsafePath)
    );
    assert_eq!(fixture.store().load("one").unwrap().to_toml(), original);
    assert!(!fixture.path("profiles/three.toml").exists());
    fixture.store().rename("one", "one").unwrap();
}

#[test]
fn rejects_traversal_device_names_and_nonportable_names_before_creating_paths() {
    let fixture = Fixture::new();
    for name in [
        "../escape",
        "C:/escape",
        "CON",
        "con",
        "con.txt",
        "nul",
        "aux",
        "com1",
        "lpt9.data",
        "name.",
        "",
        ".hidden",
        "UPPER",
        "two words",
    ] {
        assert_eq!(
            fixture.store().create(name),
            Err(StoreError::InvalidName),
            "{name}"
        );
    }
    assert!(!fixture.path("").exists());
}

#[test]
fn invalid_mismatched_project_and_oversize_files_are_reported_without_contents() {
    let fixture = Fixture::new();
    fixture.store().create("valid").unwrap();
    for (name, content) in [
        ("bad", "private unparseable data"),
        (
            "mismatch",
            "name='different'\nscope='global'\ntargets=['claude']",
        ),
        (
            "project",
            "name='project'\nscope='project'\ntargets=['claude']",
        ),
    ] {
        fs::write(fixture.path(&format!("profiles/{name}.toml")), content).unwrap();
    }
    fs::write(
        fixture.path("profiles/large.toml"),
        vec![b'x'; MAX_PROFILE_BYTES + 1],
    )
    .unwrap();
    fs::create_dir(fixture.path("profiles/folder.toml")).unwrap();
    let listing = fixture.store().list().unwrap();
    assert_eq!(listing.skipped, 5);
    assert_eq!(listing.profiles.len(), 1);
    assert_eq!(fixture.store().load("large").err(), Some(StoreError::Limit));
    assert!(!StoreError::InvalidProfile.to_string().contains("private"));
}

#[test]
fn listing_limit_fails_instead_of_returning_a_partial_list() {
    let fixture = Fixture::new();
    fixture.store().create("valid").unwrap();
    for n in 0..512 {
        fs::write(fixture.path(&format!("profiles/ignored-{n}")), "").unwrap();
    }
    assert!(matches!(fixture.store().list(), Err(StoreError::Limit)));
}

#[test]
fn concurrent_creates_never_overwrite_an_existing_destination() {
    let fixture = Fixture::new();
    fixture.store().create("existing").unwrap();
    let root = fixture.path("");
    let results: Vec<_> = (0..8)
        .map(|_| {
            let root = root.clone();
            std::thread::spawn(move || ProfileStore::new(root).create("shared"))
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect();
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert!(results
        .iter()
        .filter(|result| result.is_err())
        .all(|result| *result == Err(StoreError::Exists)));
    fixture.store().load("shared").unwrap();
}

#[test]
fn aggregate_read_budget_fails_without_exposing_a_partial_list() {
    let fixture = Fixture::new();
    fixture.store().create("valid").unwrap();
    for n in 0..33 {
        fs::write(
            fixture.path(&format!("profiles/budget-{n}.toml")),
            vec![b'x'; MAX_PROFILE_BYTES],
        )
        .unwrap();
    }
    assert!(matches!(fixture.store().list(), Err(StoreError::Limit)));
}

#[cfg(windows)]
#[test]
fn failed_source_removal_rolls_back_new_file_and_retains_backup() {
    use std::os::windows::fs::OpenOptionsExt;
    let fixture = Fixture::new();
    fixture.store().create("original").unwrap();
    let bytes = fs::read(fixture.path("profiles/original.toml")).unwrap();
    // Permit reads and writes but deny deletion while this handle is open.
    let handle = fs::OpenOptions::new()
        .read(true)
        .share_mode(3)
        .open(fixture.path("profiles/original.toml"))
        .unwrap();
    assert_eq!(
        fixture.store().rename("original", "new"),
        Err(StoreError::Io)
    );
    assert_eq!(
        fs::read(fixture.path("profiles/original.toml")).unwrap(),
        bytes
    );
    assert!(!fixture.path("profiles/new.toml").exists());
    let backup = fs::read_dir(fixture.path("backups"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path()
        .join("profiles/original.toml");
    assert_eq!(fs::read(backup).unwrap(), bytes);
    drop(handle);
}

#[cfg(unix)]
#[test]
fn rejects_symlinked_profile_and_managed_directory() {
    use std::os::unix::fs::symlink;
    let fixture = Fixture::new();
    fixture.store().create("valid").unwrap();
    symlink(
        fixture.path("profiles/valid.toml"),
        fixture.path("profiles/link.toml"),
    )
    .unwrap();
    assert_eq!(
        fixture.store().load("link").err(),
        Some(StoreError::UnsafePath)
    );
    assert_eq!(fixture.store().list().unwrap().skipped, 1);
    let other = Fixture::new();
    symlink(fixture.path(""), other.path("")).unwrap();
    assert_eq!(other.store().create("escape"), Err(StoreError::UnsafePath));
}

#[cfg(windows)]
#[test]
fn rejects_junctions_without_admin_rights() {
    use std::os::windows::process::CommandExt;
    let fixture = Fixture::new();
    let target = fixture.0.join("outside");
    fs::create_dir(&target).unwrap();
    // cmd's mklink is required to create this synthetic junction, never for file removal.
    let status = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(fixture.path(""))
        .arg(&target)
        .creation_flags(0x08000000)
        .output()
        .unwrap();
    assert!(status.status.success());
    assert_eq!(
        fixture.store().create("escape"),
        Err(StoreError::UnsafePath)
    );
    assert!(fs::read_dir(target).unwrap().next().is_none());
}

/// The first-run screen creates this profile; the UI constant must pass the
/// real name validator (mocked IPC tests cannot catch a mismatch).
#[test]
fn first_run_profile_name_is_accepted_by_the_real_store() {
    let source = fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/desktop/src/lib/first-run.ts"),
    )
    .unwrap();
    let name = source
        .lines()
        .find_map(|line| {
            line.strip_prefix("export const standardProfile = \"")?
                .strip_suffix("\";")
        })
        .expect("standardProfile constant");
    let fixture = Fixture::new();
    assert_eq!(fixture.store().create(name).unwrap().name, name);
    assert!(matches!(
        fixture.store().create("Standard"),
        Err(StoreError::InvalidName)
    ));
}
