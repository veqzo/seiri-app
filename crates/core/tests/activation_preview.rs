//! No installed agents, keyrings or real home directories.
use seiri_core::{
    activation::{preview, PreviewError, Reason, Status},
    profile_store::ProfileStore,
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
        let path = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "seiri-preview-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        let f = Self(path);
        f.profile("");
        f
    }
    fn file(&self, relative: &str, bytes: impl AsRef<[u8]>) {
        let path = self.0.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    fn profile(&self, options: &str) {
        self.file(
            "seiri/profiles/test.toml",
            format!("name = 'test'\nscope = 'global'\ntargets = ['claude']\n{options}"),
        );
    }
    fn plan(&self) -> Result<seiri_core::activation::Preview, PreviewError> {
        preview(
            &ProfileStore::new(self.0.join("seiri")),
            &self.0.join("seiri"),
            &self.0.join("claude"),
            "test",
        )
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
            .starts_with("seiri-preview-"));
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn empty_preview_does_not_create_target_library_or_backup() {
    let f = Fixture::new();
    assert!(f.plan().unwrap().rows.is_empty());
    for path in ["claude", "seiri/library", "seiri/backups"] {
        assert!(!f.0.join(path).exists());
    }
}

#[test]
fn compares_bytes_and_reports_fixed_relative_targets_without_contents() {
    let f = Fixture::new();
    f.profile("agents = ['reviewer']\ncommands = ['check']\ninstructions = 'concise'\n");
    f.file("seiri/library/agents/reviewer.md", "private source\n");
    f.file("seiri/library/commands/check.md", "same\r\n");
    f.file(
        "seiri/library/instructions/concise.md",
        "new instructions\n",
    );
    f.file("claude/agents/reviewer.md", "private target\n");
    f.file("claude/commands/check.md", "same\r\n");
    let plan = f.plan().unwrap();
    assert_eq!(
        plan.rows.iter().map(|r| r.status).collect::<Vec<_>>(),
        [Status::Replace, Status::Unchanged, Status::Create]
    );
    assert_eq!(plan.rows[0].target, "~/.claude/agents/reviewer.md");
    let serialized = serde_json::to_string(&plan).unwrap();
    for value in ["private source", "private target", "new instructions"] {
        assert!(!serialized.contains(value));
    }
    assert_eq!(
        fs::read(f.0.join("claude/agents/reviewer.md")).unwrap(),
        b"private target\n"
    );
    assert!(!f.0.join("seiri/backups").exists());
}

#[test]
fn reloads_profile_and_disk_contents_on_every_preview() {
    let f = Fixture::new();
    f.profile("commands = ['check']");
    f.file("seiri/library/commands/check.md", "first");
    assert_eq!(f.plan().unwrap().rows[0].status, Status::Create);
    f.file("claude/commands/check.md", "first");
    assert_eq!(f.plan().unwrap().rows[0].status, Status::Unchanged);
    f.file("claude/commands/check.md", "second");
    assert_eq!(f.plan().unwrap().rows[0].status, Status::Replace);
    f.profile("");
    assert!(f.plan().unwrap().rows.is_empty());
}

#[test]
fn complete_skill_comparison_includes_binary_support_and_empty_directories() {
    let f = Fixture::new();
    f.profile("skills = ['sample']");
    for root in ["seiri/library", "claude"] {
        f.file(&format!("{root}/skills/sample/SKILL.md"), "# Sample\n");
        f.file(&format!("{root}/skills/sample/assets/test.bin"), [0, 255]);
        fs::create_dir_all(f.0.join(format!("{root}/skills/sample/output"))).unwrap();
    }
    assert_eq!(f.plan().unwrap().rows[0].status, Status::Unchanged);
    f.file("claude/skills/sample/assets/test.bin", [0, 254]);
    assert_eq!(f.plan().unwrap().rows[0].status, Status::Replace);
    f.file("claude/skills/sample/assets/test.bin", [0, 255]);
    fs::remove_dir(f.0.join("claude/skills/sample/output")).unwrap();
    assert_eq!(f.plan().unwrap().rows[0].status, Status::Replace);
}

#[test]
fn missing_or_unsafe_source_blocks_instead_of_proposing_a_write() {
    let f = Fixture::new();
    f.profile("commands = ['missing', 'auth']");
    f.file("seiri/library/commands/auth.md", "must not be opened");
    let plan = f.plan().unwrap();
    for row in plan.rows {
        assert_eq!(
            (row.status, row.reason),
            (Status::Blocked, Some(Reason::SourceUnavailable))
        );
    }
    f.profile("skills=['auth']");
    f.file("seiri/library/skills/auth/SKILL.md", "must not be opened");
    assert_eq!(
        f.plan().unwrap().rows[0].reason,
        Some(Reason::SourceUnavailable)
    );
}

#[test]
fn rejects_hardlinked_source_and_target() {
    let f = Fixture::new();
    f.profile("commands = ['check']");
    f.file("seiri/library/commands/check.md", "source");
    f.file("sentinel", "protected");
    fs::create_dir_all(f.0.join("claude/commands")).unwrap();
    fs::hard_link(f.0.join("sentinel"), f.0.join("claude/commands/check.md")).unwrap();
    assert_eq!(
        f.plan().unwrap().rows[0].reason,
        Some(Reason::TargetUnavailable)
    );
    fs::remove_file(f.0.join("seiri/library/commands/check.md")).unwrap();
    fs::hard_link(
        f.0.join("sentinel"),
        f.0.join("seiri/library/commands/check.md"),
    )
    .unwrap();
    assert_eq!(
        f.plan().unwrap().rows[0].reason,
        Some(Reason::SourceUnavailable)
    );
}

#[test]
fn existing_unsafe_skill_and_non_directory_parent_are_not_missing_targets() {
    let f = Fixture::new();
    f.profile("skills = ['sample']\ncommands = ['check']");
    f.file("seiri/library/skills/sample/SKILL.md", "# sample");
    f.file("seiri/library/commands/check.md", "check");
    fs::create_dir_all(f.0.join("claude/skills/sample")).unwrap();
    f.file("claude/commands", "not a directory");
    let rows = f.plan().unwrap().rows;
    // An empty real skill directory counts as absent; the non-directory parent still blocks.
    assert_eq!(rows[0].reason, None);
    assert_eq!(rows[1].reason, Some(Reason::TargetUnavailable));
    f.file("claude/skills/sample/SKILL.md", "# sample");
    f.file("claude/skills/sample/.env", "synthetic forbidden value");
    assert_eq!(
        f.plan().unwrap().rows[0].reason,
        Some(Reason::TargetUnavailable)
    );
}

#[test]
fn source_size_and_skill_entry_limits_fail_closed() {
    let f = Fixture::new();
    f.profile("commands = ['check']");
    f.file(
        "seiri/library/commands/check.md",
        vec![b'a'; 256 * 1024 + 1],
    );
    assert_eq!(f.plan().err(), Some(PreviewError::Limit));
    f.profile("skills = ['sample']");
    f.file("seiri/library/skills/sample/SKILL.md", "# sample");
    for i in 0..256 {
        f.file(&format!("seiri/library/skills/sample/file-{i}"), "small");
    }
    assert_eq!(f.plan().err(), Some(PreviewError::Limit));
}

#[test]
fn reports_opaque_tool_rules_without_their_values() {
    let f = Fixture::new();
    f.profile("[settings.claude]\nmodel = 'private-model'\n[mcp_tools]\ntools = ['private-tool']");
    let plan = f.plan().unwrap();
    assert!(plan.tool_rules_deferred);
    assert!(!serde_json::to_string(&plan).unwrap().contains("private-"));
}

#[test]
fn defers_mcp_without_opening_agent_config_or_keyring() {
    let f = Fixture::new();
    f.profile("mcp = ['tools', 'missing']");
    // Reference-only shape; even a nonexistent OS record is never resolved.
    f.file("seiri/library/mcp/tools.json", r#"{"name":"tools","transport":"stdio","command":{"$secret":"seiri/tools/mcp-0123456789abcdef0123456789abcdef-command"}}"#);
    f.file(".claude.json", [0xff]);
    f.file("claude/settings.json", [0xff]);
    f.file("claude/.credentials.json", [0xff]);
    let plan = f.plan().unwrap();
    assert_eq!(plan.rows[0].status, Status::Deferred);
    assert_eq!(plan.rows[1].status, Status::Blocked);
    assert!(!serde_json::to_string(&plan).unwrap().contains("0123456789"));
}

#[test]
fn refuses_unsupported_targets_and_instruction_projection() {
    let f = Fixture::new();
    f.file(
        "seiri/profiles/test.toml",
        "name='test'\nscope='global'\ntargets=['claude', 'codex']",
    );
    assert_eq!(f.plan().err(), Some(PreviewError::UnsupportedProfile));
    f.profile("instructions='variant'");
    f.file(
        "seiri/library/instructions/variant.md",
        "<!-- seiri:agent=codex -->\nprivate section",
    );
    assert_eq!(
        f.plan().unwrap().rows[0].reason,
        Some(Reason::InstructionSections)
    );
    f.file(
        "seiri/library/instructions/variant.md",
        "common\n<!-- seiri:agent=claude -->\nselected\n<!-- /seiri -->\n<!-- seiri:agent=codex -->\nother\n<!-- /seiri -->\n",
    );
    f.file("claude/CLAUDE.md", "common\nselected\n");
    assert_eq!(f.plan().unwrap().rows[0].status, Status::Unchanged);
    f.file(
        "seiri/library/instructions/variant.md",
        "plain instructions",
    );
    for foreign in [
        "<!-- seiri:agent=codex -->",
        "<!-- /seiri -->",
        "<!--seiri:agent=codex -->",
        "prefix <!--\t/\tseiri -->",
    ] {
        f.file("claude/CLAUDE.md", foreign);
        assert_eq!(
            f.plan().unwrap().rows[0].reason,
            Some(Reason::InstructionSections)
        );
    }
}

#[cfg(unix)]
#[test]
fn refuses_linked_roots_and_dangling_target_links() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    f.profile("commands=['check']");
    f.file("seiri/library/commands/check.md", "check");
    fs::create_dir_all(f.0.join("claude/commands")).unwrap();
    symlink(
        std::path::Path::new("missing"),
        f.0.join("claude/commands/check.md"),
    )
    .unwrap();
    assert_eq!(
        f.plan().unwrap().rows[0].reason,
        Some(Reason::TargetUnavailable)
    );
}

#[test]
fn rejects_row_limit_before_inspecting_selected_files() {
    let f = Fixture::new();
    let names = (0..513)
        .map(|i| format!("'item-{i}'"))
        .collect::<Vec<_>>()
        .join(",");
    f.profile(&format!("commands=[{names}]"));
    assert_eq!(f.plan().err(), Some(PreviewError::Limit));
}

#[test]
fn combined_snapshot_entry_limit_covers_many_small_skills() {
    let f = Fixture::new();
    let names = (0..17)
        .map(|i| format!("'skill-{i}'"))
        .collect::<Vec<_>>()
        .join(",");
    f.profile(&format!("skills=[{names}]"));
    for i in 0..17 {
        f.file(
            &format!("seiri/library/skills/skill-{i}/SKILL.md"),
            "# skill",
        );
        for j in 0..250 {
            f.file(&format!("seiri/library/skills/skill-{i}/file-{j}"), "");
        }
    }
    assert_eq!(f.plan().err(), Some(PreviewError::Limit));
}

#[test]
fn combined_read_budget_includes_invalid_mcp_documents() {
    let f = Fixture::new();
    let names = (0..257)
        .map(|i| format!("'server-{i}'"))
        .collect::<Vec<_>>()
        .join(",");
    f.profile(&format!("mcp=[{names}]"));
    let bytes = vec![b' '; 256 * 1024];
    for i in 0..257 {
        f.file(&format!("seiri/library/mcp/server-{i}.json"), &bytes);
    }
    assert_eq!(f.plan().err(), Some(PreviewError::Limit));
}

#[test]
fn invalid_markdown_still_consumes_the_combined_read_budget() {
    let f = Fixture::new();
    let names = (0..257)
        .map(|i| format!("'item-{i}'"))
        .collect::<Vec<_>>()
        .join(",");
    f.profile(&format!("commands=[{names}]"));
    let bytes = vec![0xff; 256 * 1024];
    for i in 0..257 {
        f.file(&format!("seiri/library/commands/item-{i}.md"), &bytes);
    }
    assert_eq!(f.plan().err(), Some(PreviewError::Limit));
}

#[test]
fn invalid_skill_descriptors_still_consume_the_combined_entry_budget() {
    let f = Fixture::new();
    let names = (0..17)
        .map(|i| format!("'skill-{i}'"))
        .collect::<Vec<_>>()
        .join(",");
    f.profile(&format!("skills=[{names}]"));
    for i in 0..17 {
        f.file(&format!("seiri/library/skills/skill-{i}/SKILL.md"), [0xff]);
        for j in 0..250 {
            f.file(&format!("seiri/library/skills/skill-{i}/file-{j}"), "");
        }
    }
    assert_eq!(f.plan().err(), Some(PreviewError::Limit));
}

#[cfg(windows)]
#[test]
fn refuses_junctions_in_target_roots_and_skill_support() {
    use std::os::windows::process::CommandExt;
    let f = Fixture::new();
    f.profile("skills=['sample']");
    f.file("seiri/library/skills/sample/SKILL.md", "# sample");
    f.file("claude/skills/sample/SKILL.md", "# sample");
    fs::create_dir(f.0.join("outside")).unwrap();
    for (link, target) in [
        ("claude/skills/sample/assets", "outside"),
        ("alias", "claude"),
    ] {
        let output = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(f.0.join(link))
            .arg(f.0.join(target))
            .creation_flags(0x08000000)
            .output()
            .unwrap();
        assert!(output.status.success());
    }
    assert_eq!(
        f.plan().unwrap().rows[0].reason,
        Some(Reason::TargetUnavailable)
    );
    let plan = preview(
        &ProfileStore::new(f.0.join("seiri")),
        &f.0.join("seiri"),
        &f.0.join("alias"),
        "test",
    )
    .unwrap();
    assert_eq!(plan.rows[0].reason, Some(Reason::TargetUnavailable));
}
