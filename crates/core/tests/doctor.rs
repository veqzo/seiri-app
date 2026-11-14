use seiri_core::{
    adapters::{Adapter, ClaudeCodeAdapter},
    doctor::{Report, Rule, Severity, LARGE_INSTRUCTIONS_TOKENS},
    profile_store::ProfileStore,
};
use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

#[cfg(windows)]
const BINARY: &str = "claude.exe";
#[cfg(not(windows))]
const BINARY: &str = "claude";

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static ID: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "seiri-doctor-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(path.join("seiri")).unwrap();
        fs::create_dir_all(path.join("claude")).unwrap();
        let f = Self(path);
        f.file(&format!("bin/{BINARY}"), "");
        f
    }
    fn file(&self, relative: &str, text: &str) {
        let path = self.0.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    fn path(&self) -> OsString {
        std::env::join_paths([self.0.join("bin")]).unwrap()
    }
    fn run_with(&self, claude: &Path, search_path: Option<&OsString>) -> Report {
        ClaudeCodeAdapter::new(self.0.join("seiri"), claude)
            .unwrap()
            .doctor(
                &ProfileStore::new(self.0.join("seiri")),
                search_path.map(OsString::as_os_str),
            )
    }
    fn run(&self) -> Report {
        self.run_with(&self.0.join("claude"), Some(&self.path()))
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        assert!(self
            .0
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("seiri-doctor-"));
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn rules(report: &Report) -> Vec<(Severity, Rule, &str)> {
    report
        .findings
        .iter()
        .map(|finding| (finding.severity, finding.rule, finding.subject.as_str()))
        .collect()
}

#[test]
fn a_clean_setup_has_no_finding() {
    let f = Fixture::new();
    f.file("claude/CLAUDE.md", "# Rules\n");
    f.file(
        "claude/skills/s/SKILL.md",
        "---\nname: s\ndescription: d\n---\n",
    );
    f.file("claude/agents/a.md", "---\nname: a\n---\n");
    f.file("claude/commands/c.md", "no front matter is fine\n");
    let report = f.run();
    assert_eq!(rules(&report), vec![]);
    assert_eq!(report.files_read, 4);
}

#[test]
fn reports_a_missing_binary_and_config_root_states() {
    let f = Fixture::new();
    let missing = f.run_with(&f.0.join("none"), None);
    assert_eq!(
        rules(&missing),
        vec![
            (Severity::Error, Rule::BinaryMissing, "claude"),
            (Severity::Info, Rule::ConfigRoot, "missing"),
        ]
    );
    f.file("file-root", "");
    let rejected = f.run_with(&f.0.join("file-root"), Some(&f.path()));
    assert_eq!(
        rules(&rejected),
        vec![(Severity::Error, Rule::ConfigRoot, "rejected")]
    );
}

#[test]
fn reports_front_matter_and_duplicate_names() {
    let f = Fixture::new();
    f.file("claude/skills/one/SKILL.md", "---\nname: review\n---\n");
    f.file(
        "claude/skills/review/SKILL.md",
        "---\ndescription: x\n---\n",
    );
    f.file("claude/agents/open.md", "---\nname: open\n");
    f.file("claude/agents/plain.md", "# no block\n");
    let report = f.run();
    assert_eq!(
        rules(&report),
        vec![
            (Severity::Warning, Rule::FrontMatter, "agents/open.md"),
            (Severity::Warning, Rule::FrontMatter, "agents/plain.md"),
            (Severity::Warning, Rule::DuplicateName, "review"),
        ]
    );
    let duplicate = report.findings.last().unwrap();
    assert_eq!(
        duplicate.locations,
        vec!["skills/one/SKILL.md", "skills/review/SKILL.md"]
    );
}

#[test]
fn reports_large_instructions_above_the_threshold_only() {
    let f = Fixture::new();
    f.file(
        "claude/CLAUDE.md",
        &"x".repeat(LARGE_INSTRUCTIONS_TOKENS * 3),
    );
    assert_eq!(rules(&f.run()), vec![]);
    f.file(
        "claude/CLAUDE.md",
        &"x".repeat(LARGE_INSTRUCTIONS_TOKENS * 3 + 1),
    );
    assert_eq!(
        rules(&f.run()),
        vec![(Severity::Info, Rule::LargeInstructions, "CLAUDE.md")]
    );
}

#[test]
fn reports_inventory_issues_and_never_opens_credential_names() {
    let f = Fixture::new();
    f.file("claude/skills/empty/notes.txt", "");
    f.file("claude/agents/credentials.md", "---\nname: x\n---\n");
    f.file("claude/.credentials.json", "{\"not\":\"read\"}");
    let report = f.run();
    assert_eq!(
        rules(&report),
        vec![
            (Severity::Warning, Rule::Inventory, "agents/credentials.md"),
            (Severity::Warning, Rule::Inventory, "skills/empty/SKILL.md"),
        ]
    );
    assert_eq!(report.files_read, 0);
}

#[test]
fn a_loose_license_file_in_skills_is_a_hint_not_a_warning() {
    let f = Fixture::new();
    f.file("claude/skills/LICENSE.md", "MIT");
    f.file("claude/skills/credentials.md", "secret");
    let report = f.run();
    assert_eq!(
        rules(&report),
        vec![
            (Severity::Info, Rule::LooseSkillFile, "skills/LICENSE.md"),
            (
                Severity::Info,
                Rule::LooseSkillFile,
                "skills/credentials.md"
            ),
        ]
    );
    assert_eq!(report.files_read, 0);
}

#[test]
fn reports_stale_profile_references() {
    let f = Fixture::new();
    f.file(
        "seiri/profiles/p.toml",
        "name='p'\nscope='global'\ntargets=['claude']\nskills=['gone']\ncommands=['kept']\n",
    );
    f.file("seiri/library/commands/kept.md", "kept\n");
    let report = f.run();
    assert_eq!(
        rules(&report),
        vec![(Severity::Warning, Rule::StaleReference, "p")]
    );
    assert_eq!(
        report.findings[0].locations,
        vec!["profiles/p.toml", "skill:gone"]
    );
    assert_eq!(report.profiles_checked, 1);
}

#[cfg(unix)]
#[test]
fn reports_a_broken_link_but_not_a_working_one() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    f.file("target/SKILL.md", "---\nname: t\n---\n");
    fs::create_dir_all(f.0.join("claude/skills")).unwrap();
    symlink(f.0.join("target"), f.0.join("claude/skills/works")).unwrap();
    symlink(f.0.join("gone"), f.0.join("claude/skills/broken")).unwrap();
    assert_eq!(
        rules(&f.run()),
        vec![(Severity::Error, Rule::BrokenLink, "skills/broken")]
    );
}

#[cfg(windows)]
#[test]
fn reports_a_broken_junction_but_not_a_working_one() {
    let f = Fixture::new();
    f.file("target/SKILL.md", "---\nname: t\n---\n");
    f.file("gone/SKILL.md", "---\nname: g\n---\n");
    fs::create_dir_all(f.0.join("claude/skills")).unwrap();
    junction::create(f.0.join("target"), f.0.join("claude/skills/works")).unwrap();
    junction::create(f.0.join("gone"), f.0.join("claude/skills/broken")).unwrap();
    fs::remove_dir_all(f.0.join("gone")).unwrap();
    assert_eq!(
        rules(&f.run()),
        vec![(Severity::Error, Rule::BrokenLink, "skills/broken")]
    );
}
