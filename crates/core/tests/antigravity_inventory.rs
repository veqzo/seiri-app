//! All inputs are synthetic; no installed agent or real home is inspected.
use seiri_core::{
    adapters::{
        antigravity::{AntigravityInventory, MAX_COLLECTION_ENTRIES},
        IssueKind, ItemKind, RootStatus,
    },
    profiles::AgentId,
};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let parent = std::env::temp_dir().canonicalize().unwrap();
        loop {
            let path = parent.join(format!(
                "seiri-agy-inventory-{}-{}",
                std::process::id(),
                SEQUENCE.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("fixture creation failed: {error}"),
            }
        }
    }
    fn path(&self) -> &std::path::Path {
        &self.0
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
            .starts_with("seiri-agy-inventory-"));
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn file(root: &std::path::Path, relative: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    // Invalid bytes confirm metadata inspection does not parse content.
    fs::write(path, [0xff, 0, 0xfe]).unwrap();
}

#[test]
fn finds_only_documented_candidates_and_never_reads_content() {
    let fixture = Fixture::new();
    let root = fixture.path().canonicalize().unwrap();
    for path in [
        "skills/z/SKILL.md",
        "skills/a/SKILL.md",
        "AGENTS.md",
        "mcp_config.json",
        "skills/.hidden/SKILL.md",
        "rules/ignore.md",
        "other/SKILL.md",
    ] {
        file(&root, path);
    }
    let inventory = AntigravityInventory::new(&root).unwrap().scan();
    assert_eq!(inventory.root_status, RootStatus::Present);
    assert!(inventory.issues.is_empty());
    assert_eq!(
        inventory
            .items
            .iter()
            .map(|i| (i.kind, i.relative_path.clone()))
            .collect::<Vec<_>>(),
        vec![
            (ItemKind::Instructions, PathBuf::from("AGENTS.md")),
            (ItemKind::Skill, PathBuf::from("skills/a/SKILL.md")),
            (ItemKind::Skill, PathBuf::from("skills/z/SKILL.md")),
        ]
    );
}

#[test]
fn validates_roots_and_reports_missing_or_wrong_types() {
    assert!(AntigravityInventory::new("relative").is_err());
    let fixture = Fixture::new();
    let root = fixture.path().canonicalize().unwrap();
    assert!(AntigravityInventory::new(std::path::PathBuf::from(format!(
        "{}{sep}a{sep}..{sep}b",
        root.display(),
        sep = std::path::MAIN_SEPARATOR
    )))
    .is_err());
    let missing = AntigravityInventory::new(root.join("missing"))
        .unwrap()
        .scan();
    assert_eq!(missing.root_status, RootStatus::Missing);
    file(&root, "skills/loose");
    fs::create_dir_all(root.join("skills/empty")).unwrap();
    fs::create_dir_all(root.join("skills/wrong/SKILL.md")).unwrap();
    let result = AntigravityInventory::new(&root).unwrap().scan();
    assert!(result
        .issues
        .iter()
        .any(|i| i.kind == IssueKind::LooseSkillFile));
    assert!(result
        .issues
        .iter()
        .any(|i| i.kind == IssueKind::MissingSkillManifest));
    assert!(result
        .issues
        .iter()
        .any(|i| i.kind == IssueKind::UnexpectedFileType));
}

#[test]
fn exceeding_limit_omits_entire_collection() {
    let fixture = Fixture::new();
    let root = fixture.path().canonicalize().unwrap();
    for i in 0..=MAX_COLLECTION_ENTRIES {
        file(&root, &format!("skills/s{i}/SKILL.md"));
    }
    file(&root, "AGENTS.md");
    let result = AntigravityInventory::new(&root).unwrap().scan();
    assert_eq!(result.items.len(), 1);
    assert_eq!(result.items[0].kind, ItemKind::Instructions);
    assert_eq!(result.issues[0].kind, IssueKind::CollectionLimitExceeded);
}

#[test]
fn detects_only_binary_in_supplied_absolute_search_path() {
    let fixture = Fixture::new();
    let root = fixture.path().canonicalize().unwrap();
    #[cfg(windows)]
    let binary = "agy.exe";
    #[cfg(not(windows))]
    let binary = "agy";
    file(&root, binary);
    let inventory = AntigravityInventory::new(&root).unwrap();
    let found = inventory.detect(Some(root.as_os_str()));
    assert_eq!(found.agent, AgentId::Antigravity);
    assert_eq!(found.binary, Some(root.join(binary)));
    assert_eq!(
        inventory.detect(Some(std::ffi::OsStr::new("."))).binary,
        None
    );
    assert_eq!(inventory.detect(None).binary, None);
}

#[cfg(unix)]
#[test]
fn rejects_links_for_root_skills_and_manifest() {
    use std::os::unix::fs::symlink;
    let fixture = Fixture::new();
    let root = fixture.path().canonicalize().unwrap();
    fs::create_dir(root.join("target")).unwrap();
    symlink(root.join("target"), root.join("root-link")).unwrap();
    assert_eq!(
        AntigravityInventory::new(root.join("root-link"))
            .unwrap()
            .scan()
            .root_status,
        RootStatus::Rejected
    );
    fs::create_dir(root.join("config")).unwrap();
    symlink(root.join("target"), root.join("config/skills")).unwrap();
    let report = AntigravityInventory::new(root.join("config"))
        .unwrap()
        .scan();
    assert_eq!(report.issues[0].kind, IssueKind::LinkOrReparsePoint);
    fs::remove_file(root.join("config/skills")).unwrap();
    fs::create_dir_all(root.join("config/skills/skill")).unwrap();
    symlink(root.join("target"), root.join("config/skills/link")).unwrap();
    symlink(
        root.join("target"),
        root.join("config/skills/skill/SKILL.md"),
    )
    .unwrap();
    let report = AntigravityInventory::new(root.join("config"))
        .unwrap()
        .scan();
    assert_eq!(
        report
            .issues
            .iter()
            .filter(|i| i.kind == IssueKind::LinkOrReparsePoint)
            .count(),
        2
    );
    assert!(report.items.is_empty());
}
