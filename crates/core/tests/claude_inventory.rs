//! Synthetic layout modeled on the documented Claude Code 2.1.322 paths.
//! No installed agent, home directory or real credential files are used.

use seiri_core::adapters::claude_code::{
    ClaudeCodeInventory, Inventory, IssueKind, RootStatus, MAX_COLLECTION_ENTRIES,
};
use seiri_core::adapters::ItemKind;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let parent = std::env::temp_dir().canonicalize().unwrap();
        loop {
            let root = parent.join(format!(
                "seiri-inventory-{}-{}",
                std::process::id(),
                SEQUENCE.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&root) {
                Ok(()) => return Self(root),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("Cannot create test fixture: {error}"),
            }
        }
    }

    fn file(&self, relative: &str) {
        let path = self.0.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        // Deliberately invalid UTF-8: inventory cannot depend on content parsing.
        fs::write(path, [0xff, 0x00, 0xfe]).unwrap();
    }

    fn scan(&self) -> Inventory {
        ClaudeCodeInventory::new(self.0.clone()).unwrap().scan()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // Remove only the unique directory this fixture created. Standard
        // remove_dir_all does not recurse into symlink/junction targets.
        let parent = std::env::temp_dir().canonicalize().unwrap();
        assert_eq!(self.0.parent(), Some(parent.as_path()));
        assert!(self
            .0
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("seiri-inventory-"));
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[cfg(any(unix, windows))]
fn assert_root_link_rejected(path: &Path) {
    for suffix in [
        String::new(),
        std::path::MAIN_SEPARATOR.to_string(),
        format!("{}.", std::path::MAIN_SEPARATOR),
    ] {
        let mut raw = path.as_os_str().to_os_string();
        raw.push(suffix);
        let root = ClaudeCodeInventory::new(PathBuf::from(raw)).unwrap().scan();
        assert_eq!(root.root_status, RootStatus::Rejected);
        assert_eq!(root.issues[0].kind, IssueKind::LinkOrReparsePoint);
    }
}

#[test]
fn rejects_relative_and_parent_traversal_roots_before_access() {
    assert!(ClaudeCodeInventory::new(".claude").is_err());
    let fixture = Fixture::new();
    // PathBuf::join normalizes parent components for Windows verbatim roots.
    // Preserve the raw input so this exercises constructor validation.
    let separator = std::path::MAIN_SEPARATOR;
    let raw = format!(
        "{}{separator}child{separator}..{separator}other",
        fixture.0.display()
    );
    assert!(ClaudeCodeInventory::new(raw).is_err());
}

#[test]
fn missing_root_is_distinct_from_empty_existing_root() {
    let fixture = Fixture::new();
    let missing = ClaudeCodeInventory::new(fixture.0.join("missing"))
        .unwrap()
        .scan();
    assert_eq!(missing.root_status, RootStatus::Missing);
    assert!(missing.items.is_empty() && missing.issues.is_empty());
    let present = fixture.scan();
    assert_eq!(present.root_status, RootStatus::Present);
    assert!(present.items.is_empty() && present.issues.is_empty());
}

#[test]
fn recognizes_only_allowlisted_candidates_in_sorted_order_without_reading_contents() {
    let fixture = Fixture::new();
    for path in [
        "skills/zeta/SKILL.md",
        "skills/alpha/SKILL.md",
        "CLAUDE.md",
        "commands/run.md",
        "agents/reviewer.md",
    ] {
        fixture.file(path);
    }
    let report = fixture.scan();
    assert_eq!(report.root_status, RootStatus::Present);
    assert!(report.issues.is_empty());
    let actual: Vec<_> = report
        .items
        .iter()
        .map(|item| (item.kind, item.relative_path.clone()))
        .collect();
    let expected = [
        (ItemKind::Instructions, "CLAUDE.md"),
        (ItemKind::Agent, "agents/reviewer.md"),
        (ItemKind::Command, "commands/run.md"),
        (ItemKind::Skill, "skills/alpha/SKILL.md"),
        (ItemKind::Skill, "skills/zeta/SKILL.md"),
    ]
    .map(|(kind, path)| (kind, PathBuf::from(path)));
    assert_eq!(actual, expected);
    assert_eq!(fixture.scan(), report);
}

#[test]
fn ignores_credentials_settings_sessions_unknown_hidden_and_nested_paths() {
    let fixture = Fixture::new();
    for path in [
        ".credentials.json",
        "settings.json",
        ".env",
        "projects/session.jsonl",
        "plugins/secret.md",
        "rules/rule.md",
        "unknown/SKILL.md",
        "skills/.hidden/SKILL.md",
        "agents/.env.md",
        "commands/.credentials.md",
        "agents/nested/agent.md",
        "commands/nested/command.md",
        "commands/config.json",
    ] {
        fixture.file(path);
    }
    let report = fixture.scan();
    assert!(report.items.is_empty());
    assert!(report.issues.is_empty());
}

#[test]
fn inspection_errors_are_reported_instead_of_claiming_a_missing_root() {
    let fixture = Fixture::new();
    let mut invalid = fixture.0.as_os_str().to_os_string();
    invalid.push(format!("{}invalid\0root", std::path::MAIN_SEPARATOR));
    let report = ClaudeCodeInventory::new(PathBuf::from(invalid))
        .unwrap()
        .scan();
    assert_eq!(report.root_status, RootStatus::Rejected);
    assert!(report.items.is_empty());
    assert_eq!(report.issues.len(), 1);
    assert_eq!(
        report.issues[0].kind,
        IssueKind::Io(std::io::ErrorKind::InvalidInput)
    );
}

#[test]
fn reports_wrong_root_and_collection_types() {
    let fixture = Fixture::new();
    fixture.file("file-root");
    let root = ClaudeCodeInventory::new(fixture.0.join("file-root"))
        .unwrap()
        .scan();
    assert_eq!(root.root_status, RootStatus::Rejected);
    assert_eq!(root.issues[0].kind, IssueKind::UnexpectedFileType);
    fixture.file("skills");
    let report = fixture.scan();
    assert_eq!(report.issues[0].relative_path, Path::new("skills"));
    assert_eq!(report.issues[0].kind, IssueKind::UnexpectedFileType);
}

#[test]
fn reports_missing_manifests_and_wrong_candidate_types_without_hiding_valid_items() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.0.join("skills/empty")).unwrap();
    fs::create_dir_all(fixture.0.join("skills/wrong/SKILL.md")).unwrap();
    fs::create_dir_all(fixture.0.join("agents/directory.md")).unwrap();
    fixture.file("skills/file");
    fixture.file("commands/valid.md");
    let report = fixture.scan();
    assert_eq!(report.items.len(), 1);
    assert_eq!(report.items[0].kind, ItemKind::Command);
    assert_eq!(report.issues.len(), 4);
    assert!(report
        .issues
        .iter()
        .any(|issue| issue.kind == IssueKind::MissingSkillManifest));
    assert_eq!(
        report
            .issues
            .iter()
            .filter(|issue| issue.kind == IssueKind::UnexpectedFileType)
            .count(),
        2
    );
    assert!(report
        .issues
        .iter()
        .any(|issue| issue.kind == IssueKind::LooseSkillFile
            && issue.relative_path == Path::new("skills/file")));
}

#[test]
fn collection_limit_omits_the_whole_collection_and_preserves_other_collections() {
    let fixture = Fixture::new();
    for index in 0..=MAX_COLLECTION_ENTRIES {
        fixture.file(&format!("agents/agent-{index}.md"));
    }
    fixture.file("commands/valid.md");
    let report = fixture.scan();
    assert_eq!(report.items.len(), 1);
    assert_eq!(report.items[0].kind, ItemKind::Command);
    assert_eq!(report.issues.len(), 1);
    assert_eq!(report.issues[0].relative_path, Path::new("agents"));
    assert_eq!(report.issues[0].kind, IssueKind::CollectionLimitExceeded);
    fs::remove_file(
        fixture
            .0
            .join(format!("agents/agent-{MAX_COLLECTION_ENTRIES}.md")),
    )
    .unwrap();
    let at_limit = fixture.scan();
    assert!(at_limit.issues.is_empty());
    assert_eq!(at_limit.items.len(), MAX_COLLECTION_ENTRIES + 1);
}

#[cfg(unix)]
#[test]
fn skips_file_directory_dangling_and_root_symlinks() {
    use std::os::unix::fs::symlink;
    let fixture = Fixture::new();
    let outside = Fixture::new();
    outside.file("SKILL.md");
    outside.file("secret.md");
    fs::create_dir_all(fixture.0.join("skills/leaf")).unwrap();
    fs::create_dir_all(fixture.0.join("agents")).unwrap();
    symlink(&outside.0, fixture.0.join("skills/linked")).unwrap();
    symlink(
        outside.0.join("secret.md"),
        fixture.0.join("skills/leaf/SKILL.md"),
    )
    .unwrap();
    symlink(
        outside.0.join("absent"),
        fixture.0.join("agents/dangling.md"),
    )
    .unwrap();
    symlink(&outside.0, fixture.0.join("commands")).unwrap();
    symlink(outside.0.join("secret.md"), fixture.0.join("CLAUDE.md")).unwrap();
    let report = fixture.scan();
    assert!(report.items.is_empty());
    assert_eq!(report.issues.len(), 5);
    assert!(report
        .issues
        .iter()
        .all(|issue| issue.kind == IssueKind::LinkOrReparsePoint));
    symlink(&outside.0, fixture.0.join("root-link")).unwrap();
    assert_root_link_rejected(&fixture.0.join("root-link"));
    assert!(outside.0.join("SKILL.md").exists());
}

#[cfg(windows)]
#[test]
fn skips_windows_junctions_without_admin_rights() {
    fn junction(path: &Path, target: &Path) {
        // PowerShell -Command reparses trailing arguments as source. Keep the
        // command constant and pass paths through this child process's env.
        let output = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command",
                "New-Item -ItemType Junction -Path $env:SEIRI_TEST_JUNCTION_LINK -Target $env:SEIRI_TEST_JUNCTION_TARGET -ErrorAction Stop | Out-Null"])
            .env("SEIRI_TEST_JUNCTION_LINK", path)
            .env("SEIRI_TEST_JUNCTION_TARGET", target)
            .output().unwrap();
        assert!(
            output.status.success(),
            "Junction fixture failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let fixture = Fixture::new();
    let outside = Fixture::new();
    outside.file("SKILL.md");
    outside.file("agent.md");
    fs::create_dir_all(fixture.0.join("skills")).unwrap();
    junction(&fixture.0.join("skills/linked"), &outside.0);
    junction(&fixture.0.join("agents"), &outside.0);
    outside.file("target ; & ' sample/SKILL.md");
    junction(
        &fixture.0.join("root ; & ' link"),
        &outside.0.join("target ; & ' sample"),
    );
    let report = fixture.scan();
    assert!(report.items.is_empty());
    assert_eq!(report.issues.len(), 2);
    assert!(report
        .issues
        .iter()
        .all(|issue| issue.kind == IssueKind::LinkOrReparsePoint));
    assert_root_link_rejected(&fixture.0.join("root ; & ' link"));
    // Exercise cleanup while the target still exists; it must survive.
    drop(fixture);
    assert!(outside.0.join("SKILL.md").exists());
}
