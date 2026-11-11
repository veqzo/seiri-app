//! Synthetic roots only; no installed agent or user credentials.
use seiri_core::{
    library::{Kind, LibraryError, LibraryStore},
    profile_store::{ProfileStore, StoreError},
    profiles::{ProfileDocument, ProfileReferences},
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
            "seiri-library-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
    fn source(&self) -> PathBuf {
        self.0.join("claude")
    }
    fn local(&self) -> PathBuf {
        self.0.join("seiri")
    }
    fn library(&self) -> LibraryStore {
        LibraryStore::new(self.local())
    }
    fn profiles(&self) -> ProfileStore {
        ProfileStore::new(self.local())
    }
    fn file(&self, relative: &str, bytes: impl AsRef<[u8]>) {
        let path = self.0.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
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
            .starts_with("seiri-library-"));
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn absent_source_and_library_are_distinct_and_have_no_write_side_effect() {
    let f = Fixture::new();
    assert!(f.library().list().unwrap().items.is_empty());
    assert!(
        f.library()
            .import_claude(&f.source())
            .unwrap()
            .source_missing
    );
    assert!(!f.local().exists());
}

#[test]
fn imports_complete_skill_and_markdown_without_modifying_sources_or_overwriting_library() {
    let f = Fixture::new();
    let descriptor = "---\nname: sample\ndescription: fixture\n---\n# Skill\n";
    f.file("claude/skills/sample/SKILL.md", descriptor);
    f.file("claude/skills/sample/scripts/run.py", "print('fixture')\n");
    f.file("claude/skills/sample/assets/bytes.bin", [0, 255, 42]);
    fs::create_dir_all(f.source().join("skills/sample/output")).unwrap();
    f.file("claude/agents/reviewer.md", "# Reviewer\r\n");
    f.file("claude/commands/check.md", "# Check\n");
    f.file("claude/CLAUDE.md", "# Global\r\n");
    // Forbidden root entries are never candidates.
    f.file("claude/.credentials.json", [0xff]);
    f.file("claude/.env", [0xff]);
    f.file("claude/settings.json", [0xff]);
    f.file("claude/projects/history.jsonl", [0xff]);
    let result = f.library().import_claude(&f.source()).unwrap();
    assert_eq!((result.imported, result.rejected, result.failed), (4, 0, 0));
    assert_eq!(
        fs::read(f.local().join("library/skills/sample/assets/bytes.bin")).unwrap(),
        [0, 255, 42]
    );
    assert!(f.local().join("library/skills/sample/output").is_dir());
    assert_eq!(
        f.library().preview(Kind::Skill, "sample").unwrap(),
        descriptor
    );
    assert_eq!(
        f.library()
            .preview(Kind::Instructions, "claude-global")
            .unwrap(),
        "# Global\r\n"
    );
    f.file("claude/agents/reviewer.md", "# New source\n");
    let repeated = f.library().import_claude(&f.source()).unwrap();
    assert_eq!((repeated.imported, repeated.conflicts), (0, 4));
    assert_eq!(
        f.library().preview(Kind::Agent, "reviewer").unwrap(),
        "# Reviewer\r\n"
    );
    assert_eq!(
        fs::read_to_string(f.source().join("agents/reviewer.md")).unwrap(),
        "# New source\n"
    );
    assert_eq!(f.library().list().unwrap().items.len(), 4);
}

#[test]
fn credential_support_names_reject_the_entire_skill() {
    let f = Fixture::new();
    for (index, name) in [
        ".env",
        ".env.local",
        ".credentials.json",
        "credentials.toml",
        "auth.json",
        "tokens.txt",
        "id_rsa",
        "id_ecdsa",
        "id_dsa",
        "id_ed25519",
        "application_default_credentials.json",
        "secret.pem",
        "private.key",
    ]
    .iter()
    .enumerate()
    {
        f.file(&format!("claude/skills/unsafe-{index}/SKILL.md"), "# Skill");
        f.file(&format!("claude/skills/unsafe-{index}/{name}"), [0xff]);
    }
    let report = f.library().import_claude(&f.source()).unwrap();
    assert_eq!((report.imported, report.rejected), (0, 13));
    assert!(!f.local().exists());
}

#[test]
fn malformed_names_utf8_sizes_and_collection_limits_do_not_publish_partial_items() {
    let f = Fixture::new();
    f.file("claude/agents/valid.md", "# Valid");
    f.file("claude/agents/UPPER.md", "# Invalid name");
    f.file("claude/agents/invalid.md", [0xff]);
    f.file("claude/agents/large.md", vec![b'x'; 256 * 1024 + 1]);
    f.file("claude/skills/oversized/SKILL.md", "# Large");
    f.file(
        "claude/skills/oversized/resource.bin",
        vec![0; 1024 * 1024 + 1],
    );
    let report = f.library().import_claude(&f.source()).unwrap();
    assert_eq!((report.imported, report.rejected), (1, 4));
    assert!(!f.local().join("library/skills/oversized").exists());
    for n in 0..512 {
        f.file(&format!("claude/agents/item-{n}.md"), "# Item");
    }
    assert!(matches!(
        f.library().import_claude(&f.source()),
        Err(LibraryError::Limit)
    ));
}

#[test]
fn preview_rejects_paths_devices_and_unknown_kinds() {
    let f = Fixture::new();
    for name in ["../escape", "C:/outside", "con", ".env", "nul.txt", "name."] {
        assert_eq!(
            f.library().preview(Kind::Agent, name),
            Err(LibraryError::Invalid)
        );
    }
    assert_eq!(Kind::parse("../settings"), Err(LibraryError::Invalid));
}

#[test]
fn saving_references_keeps_unknown_settings_mcp_comments_and_exact_backup() {
    let f = Fixture::new();
    f.profiles().create("backend").unwrap();
    f.file("claude/skills/new/SKILL.md", "# New");
    f.file("claude/agents/reviewer.md", "# Review");
    f.file("claude/commands/check.md", "# Check");
    f.file("claude/CLAUDE.md", "# Global");
    f.library().import_claude(&f.source()).unwrap();
    let original = "# Profile comment\r\nname='backend'\r\nscope='global'\r\ntargets=['claude', 'codex']\r\nskills = [\r\n # retained entry comment\r\n 'missing', # retained trailing comment\r\n]\r\nmcp=['keep']\r\n[settings.claude]\r\nforeign = { nested = [1, 2] } # setting comment\r\n[mcp_tools]\r\nkeep=['one']\r\n";
    f.file("seiri/profiles/backend.toml", original);
    let expected = f.profiles().load("backend").unwrap().summary().references();
    let references = ProfileReferences {
        mcp: expected.mcp.clone(),
        skills: vec!["missing".into(), "new".into()],
        agents: vec!["reviewer".into()],
        commands: vec!["check".into()],
        instructions: Some("claude-global".into()),
    };
    f.profiles()
        .save_references("backend", &expected, &references)
        .unwrap();
    let saved = f.profiles().load("backend").unwrap();
    assert_eq!(saved.summary().references(), references);
    assert_eq!(saved.summary().mcp, ["keep"]);
    let source = saved.to_toml();
    for preserved in [
        "# Profile comment",
        "# retained entry comment",
        "# retained trailing comment",
        "foreign = { nested = [1, 2] } # setting comment",
        "[mcp_tools]",
    ] {
        assert!(source.contains(preserved), "{preserved}");
    }
    let backup = fs::read_dir(f.local().join("backups"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path()
        .join("profiles/backend.toml");
    assert_eq!(fs::read(backup).unwrap(), original.as_bytes());
    assert_eq!(
        f.profiles()
            .save_references("backend", &expected, &expected),
        Err(StoreError::Conflict)
    );
    f.profiles()
        .save_references("backend", &references, &references)
        .unwrap();
    assert_eq!(fs::read_dir(f.local().join("backups")).unwrap().count(), 1);
}

#[test]
fn invalid_or_new_missing_references_leave_file_and_backup_state_untouched() {
    let f = Fixture::new();
    f.profiles().create("backend").unwrap();
    let original = f.profiles().load("backend").unwrap().to_toml();
    for name in ["not-present", "../escape", "invalid space"] {
        let references = ProfileReferences {
            skills: vec![name.into()],
            ..Default::default()
        };
        assert_eq!(
            f.profiles()
                .save_references("backend", &ProfileReferences::default(), &references),
            Err(StoreError::InvalidProfile)
        );
    }
    assert_eq!(f.profiles().load("backend").unwrap().to_toml(), original);
    assert!(!f.local().join("backups").exists());
    let mut parsed = ProfileDocument::parse(&original).unwrap();
    assert!(parsed
        .set_references(&ProfileReferences {
            skills: vec!["x".repeat(256 * 1024 + 1)],
            ..Default::default()
        })
        .is_err());
    assert_eq!(parsed.to_toml(), original);
}

#[test]
fn hard_linked_descriptor_is_rejected_before_content_read() {
    let f = Fixture::new();
    f.file("claude/CLAUDE.md", "# Global");
    f.file("outside", "generated synthetic sentinel");
    fs::create_dir_all(f.source().join("agents")).unwrap();
    fs::hard_link(f.0.join("outside"), f.source().join("agents/linked.md")).unwrap();
    let report = f.library().import_claude(&f.source()).unwrap();
    assert_eq!((report.imported, report.rejected), (1, 1));
}

#[cfg(windows)]
#[test]
fn junctions_in_source_ancestors_collections_and_skill_support_never_reach_content() {
    use std::os::windows::process::CommandExt;
    let f = Fixture::new();
    f.file("outside/SKILL.md", "# External");
    f.file("claude/skills/sample/SKILL.md", "# Valid");
    for (link, target) in [
        ("claude/agents", "outside"),
        ("claude/skills/sample/assets", "outside"),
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
    let report = f.library().import_claude(&f.source()).unwrap();
    assert_eq!(report.imported, 0);
    assert_eq!(report.rejected, 2);
    let output = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(f.0.join("alias"))
        .arg(&f.0)
        .creation_flags(0x08000000)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(f
        .library()
        .import_claude(&f.0.join("alias/claude"))
        .is_err());
}

#[cfg(unix)]
#[test]
fn symlinks_in_source_root_descriptors_and_support_are_rejected() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    f.file("outside", "synthetic sentinel");
    f.file("claude/skills/sample/SKILL.md", "# Valid");
    fs::create_dir_all(f.source().join("agents")).unwrap();
    symlink(f.0.join("outside"), f.source().join("agents/linked.md")).unwrap();
    symlink(f.0.join("outside"), f.source().join("skills/sample/asset")).unwrap();
    let report = f.library().import_claude(&f.source()).unwrap();
    assert_eq!((report.imported, report.rejected), (0, 2));
    symlink(f.source(), f.0.join("alias")).unwrap();
    assert!(f.library().import_claude(&f.0.join("alias")).is_err());
}
