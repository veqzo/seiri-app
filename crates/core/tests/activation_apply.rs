use seiri_core::{
    activation_apply::{self, ActivationError},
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
            "seiri-apply-{}-{}",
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
    fn draft(&self, name: &str) -> activation_apply::Draft {
        activation_apply::prepare(
            &ProfileStore::new(self.0.join("seiri")),
            &self.0.join("seiri"),
            &self.0.join("claude"),
            name,
        )
    }
    fn apply(&self, name: &str) -> String {
        let draft = self.draft(name);
        assert!(draft.view.blockers.is_empty(), "{:?}", draft.view.blockers);
        draft
            .plan
            .unwrap()
            .apply(
                &ProfileStore::new(self.0.join("seiri")),
                &self.0.join("seiri"),
                &self.0.join("claude"),
                true,
            )
            .unwrap()
            .id
    }
    fn undo(&self, id: &str) -> Result<(), ActivationError> {
        activation_apply::undo(&self.0.join("seiri"), &self.0.join("claude"), id, true).map(|_| ())
    }
    fn bytes(&self, path: &str) -> Vec<u8> {
        fs::read(self.0.join(path)).unwrap()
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
            .starts_with("seiri-apply-"));
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn instruction_sections_filter_restore_and_block_invalid_or_foreign_markers() {
    let f = Fixture::new();
    f.profile("a", "instructions='first'");
    f.profile("b", "instructions='second'");
    f.file("seiri/library/instructions/first.md", "common\r\n<!-- seiri:agent=claude -->\nClaude\n<!-- /seiri -->\n<!-- seiri:agent=codex -->\nCodex\n<!-- /seiri -->\nend");
    f.file("seiri/library/instructions/second.md", "other");
    f.file("claude/CLAUDE.md", "foreign");
    f.apply("a");
    assert_eq!(f.bytes("claude/CLAUDE.md"), b"common\r\nClaude\nend");
    f.apply("b");
    f.apply("a");
    assert_eq!(f.bytes("claude/CLAUDE.md"), b"common\r\nClaude\nend");
    f.file(
        "seiri/library/instructions/second.md",
        "<!--seiri:agent=codex -->\nunsafe",
    );
    let draft = f.draft("b");
    assert!(!draft.view.blockers.is_empty());
    assert!(draft.plan.is_none());
    assert_eq!(f.bytes("claude/CLAUDE.md"), b"common\r\nClaude\nend");

    let other = Fixture::new();
    other.profile("a", "instructions='first'");
    other.file("seiri/library/instructions/first.md", "safe");
    for foreign in [
        b"<!-- seiri:agent=codex -->".as_slice(),
        b"<!-- /seiri -->",
        b"<!--seiri:agent=codex -->",
        b"prefix <!--\t/\tseiri -->",
        b"\xff",
    ] {
        other.file("claude/CLAUDE.md", foreign);
        let draft = other.draft("a");
        assert!(!draft.view.blockers.is_empty());
        assert!(draft.plan.is_none());
        assert_eq!(other.bytes("claude/CLAUDE.md"), foreign);
    }
}

#[test]
fn rendered_instructions_are_byte_exact_and_undo_returns_to_the_baseline() {
    let f = Fixture::new();
    f.profile("a", "instructions='first'");
    f.profile("b", "instructions='plain'");
    let marked = "é common\r\n<!-- seiri:agent=claude -->\nC1\r\n<!-- /seiri -->\n<!-- seiri:agent=codex -->\nX\n<!-- /seiri -->\n<!-- seiri:agent=claude -->\r\nC2\n<!-- /seiri -->\ntail\r\nno final newline";
    let plain = "終 plain\r\nmixed\nno final newline";
    f.file("seiri/library/instructions/first.md", marked);
    f.file("seiri/library/instructions/plain.md", plain);
    f.file("claude/CLAUDE.md", "foreign\r\n");
    let a = f.apply("a");
    let rendered = "é common\r\nC1\r\nC2\ntail\r\nno final newline".as_bytes();
    assert_eq!(f.bytes("claude/CLAUDE.md"), rendered);
    let b = f.apply("b");
    assert_eq!(f.bytes("claude/CLAUDE.md"), plain.as_bytes());
    let again = f.apply("a");
    assert_eq!(f.bytes("claude/CLAUDE.md"), rendered);
    f.undo(&again).unwrap();
    assert_eq!(f.bytes("claude/CLAUDE.md"), plain.as_bytes());
    f.undo(&b).unwrap();
    assert_eq!(f.bytes("claude/CLAUDE.md"), rendered);
    f.undo(&a).unwrap();
    assert_eq!(f.bytes("claude/CLAUDE.md"), b"foreign\r\n");
}

#[test]
fn invalid_markers_block_with_a_clear_message_and_change_nothing() {
    let f = Fixture::new();
    f.profile("a", "instructions='first'");
    f.file("claude/CLAUDE.md", "foreign");
    for source in [
        "<!-- seiri:agent=claude -->\nunclosed",
        "<!-- seiri:agent=other -->\nx\n<!-- /seiri -->",
        "<!-- seiri:agent=claude -->\n<!-- seiri:agent=codex -->\n<!-- /seiri -->",
        "```\n<!--seiri:agent=claude -->\n```",
        "a\rb",
    ] {
        f.file("seiri/library/instructions/first.md", source);
        let draft = f.draft("a");
        assert!(draft.plan.is_none(), "{source:?}");
        assert!(
            draft
                .view
                .blockers
                .contains(&ActivationError::InstructionSections.to_string()),
            "{source:?}: {:?}",
            draft.view.blockers
        );
        assert_eq!(f.bytes("claude/CLAUDE.md"), b"foreign");
    }
}

#[test]
fn switches_a_b_a_and_restores_foreign_baselines_and_unrelated_files() {
    let f = Fixture::new();
    f.profile("a", "commands=['alpha']\ninstructions='first'");
    f.profile("b", "commands=['beta']\ninstructions='second'");
    f.profile("empty", "");
    f.file("seiri/library/commands/alpha.md", "alpha\r\n");
    f.file("seiri/library/commands/beta.md", "beta\n");
    f.file("seiri/library/instructions/first.md", "first\r\n");
    f.file("seiri/library/instructions/second.md", "second\n");
    f.file("claude/commands/alpha.md", "foreign alpha\r\n");
    f.file("claude/commands/unrelated.md", "foreign untouched");
    f.file("claude/CLAUDE.md", "original instructions\r\n");
    f.apply("a");
    let a = f.bytes("claude/CLAUDE.md");
    f.apply("b");
    assert_eq!(f.bytes("claude/commands/alpha.md"), b"foreign alpha\r\n");
    assert_eq!(f.bytes("claude/commands/beta.md"), b"beta\n");
    f.apply("a");
    assert_eq!(f.bytes("claude/CLAUDE.md"), a);
    assert!(!f.0.join("claude/commands/beta.md").exists());
    f.apply("empty");
    assert_eq!(f.bytes("claude/commands/alpha.md"), b"foreign alpha\r\n");
    assert_eq!(f.bytes("claude/CLAUDE.md"), b"original instructions\r\n");
    assert_eq!(
        f.bytes("claude/commands/unrelated.md"),
        b"foreign untouched"
    );
}

#[test]
fn undo_restores_previous_ownership_across_reopen_and_can_undo_back_to_unmanaged() {
    let f = Fixture::new();
    f.profile("a", "commands=['alpha']");
    f.profile("b", "commands=['beta']");
    f.file("seiri/library/commands/alpha.md", "alpha");
    f.file("seiri/library/commands/beta.md", "beta");
    let a = f.apply("a");
    let b = f.apply("b");
    assert_eq!(f.draft("a").view.active_profile.as_deref(), Some("b"));
    f.undo(&b).unwrap();
    assert_eq!(f.draft("a").view.active_profile.as_deref(), Some("a"));
    assert_eq!(f.bytes("claude/commands/alpha.md"), b"alpha");
    assert!(!f.0.join("claude/commands/beta.md").exists());
    f.undo(&a).unwrap();
    assert!(!f.0.join("seiri/activation-state.json").exists());
    assert!(!f.0.join("claude/commands/alpha.md").exists());
}

#[test]
fn matching_foreign_files_are_archived_and_return_to_original_baseline() {
    let f = Fixture::new();
    f.profile("a", "commands=['same']");
    f.profile("empty", "");
    f.file("seiri/library/commands/same.md", "same");
    f.file("claude/commands/same.md", "same");
    assert!(f.draft("a").view.changes.is_empty());
    f.apply("a");
    f.file("seiri/library/commands/same.md", "updated");
    f.apply("a");
    f.apply("empty");
    assert_eq!(f.bytes("claude/commands/same.md"), b"same");
}

#[test]
fn copies_skill_support_and_preserves_unmanaged_extra_files() {
    let f = Fixture::new();
    f.profile("a", "skills=['sample']");
    f.profile("empty", "");
    f.file("seiri/library/skills/sample/SKILL.md", "# Sample");
    f.file("seiri/library/skills/sample/assets/data.bin", [0, 255]);
    f.file("claude/skills/sample/foreign.txt", "keep me");
    f.apply("a");
    assert_eq!(f.bytes("claude/skills/sample/assets/data.bin"), [0, 255]);
    f.apply("empty");
    assert!(!f.0.join("claude/skills/sample/SKILL.md").exists());
    assert_eq!(f.bytes("claude/skills/sample/foreign.txt"), b"keep me");
}

#[test]
fn rejects_stale_profile_library_target_and_state_without_writes() {
    for change in ["profile", "library", "target", "state"] {
        let f = Fixture::new();
        f.profile("a", "commands=['check']");
        f.file("seiri/library/commands/check.md", "source");
        let plan = f.draft("a").plan.unwrap();
        match change {
            "profile" => f.profile("a", "commands=[]"),
            "library" => f.file("seiri/library/commands/check.md", "changed"),
            "target" => f.file("claude/commands/check.md", "external"),
            _ => {
                f.apply("a");
            }
        }
        let before = fs::read(f.0.join("claude/commands/check.md")).ok();
        assert_eq!(
            plan.apply(
                &ProfileStore::new(f.0.join("seiri")),
                &f.0.join("seiri"),
                &f.0.join("claude"),
                true
            )
            .err(),
            Some(ActivationError::Conflict)
        );
        assert_eq!(fs::read(f.0.join("claude/commands/check.md")).ok(), before);
    }
}

#[test]
fn unknown_managed_drift_blocks_prepare_and_undo() {
    let f = Fixture::new();
    f.profile("a", "commands=['check']");
    f.file("seiri/library/commands/check.md", "source");
    let id = f.apply("a");
    f.file("claude/commands/check.md", "external");
    assert!(f.draft("a").plan.is_none());
    assert_eq!(f.undo(&id), Err(ActivationError::Conflict));
    assert_eq!(f.bytes("claude/commands/check.md"), b"external");
}

#[test]
fn acknowledgements_are_required_for_apply_undo_and_recover() {
    let f = Fixture::new();
    f.profile("a", "commands=['check']");
    f.file("seiri/library/commands/check.md", "source");
    assert_eq!(
        f.draft("a")
            .plan
            .unwrap()
            .apply(
                &ProfileStore::new(f.0.join("seiri")),
                &f.0.join("seiri"),
                &f.0.join("claude"),
                false
            )
            .err(),
        Some(ActivationError::Acknowledge)
    );
    assert!(!f.0.join("seiri/backups").exists());
    let id = f.apply("a");
    assert_eq!(
        activation_apply::undo(&f.0.join("seiri"), &f.0.join("claude"), &id, false).err(),
        Some(ActivationError::Acknowledge)
    );
    assert_eq!(
        activation_apply::recover(&f.0.join("seiri"), &f.0.join("claude"), false),
        Err(ActivationError::Acknowledge)
    );
}

#[test]
fn unsupported_profiles_and_empty_or_nonportable_bundles_never_offer_partial_apply() {
    let f = Fixture::new();
    f.file("seiri/library/commands/check.md", "source");
    for content in [
        "commands=['check']\nmcp=['server']",
        "commands=['check']\n[settings.claude]\nhooks={}",
        "commands=['check']\n[mcp_tools]\nserver=['tool']",
    ] {
        f.profile("a", content);
        assert!(f.draft("a").plan.is_none());
    }
    f.profile("a", "skills=['sample']");
    f.file("seiri/library/skills/sample/SKILL.md", "# Sample");
    fs::create_dir_all(f.0.join("seiri/library/skills/sample/empty")).unwrap();
    assert!(f.draft("a").plan.is_none());
    fs::remove_dir(f.0.join("seiri/library/skills/sample/empty")).unwrap();
    f.file("seiri/library/skills/sample/LONGNA~1.TXT", "alias");
    assert!(f.draft("a").plan.is_none());
    assert!(!f.0.join("seiri/backups").exists());
}

#[test]
fn malformed_state_and_baseline_indices_fail_closed_without_opening_arbitrary_paths() {
    let f = Fixture::new();
    f.profile("a", "commands=['check']");
    f.file("seiri/library/commands/check.md", "source");
    f.apply("a");
    let state = f.bytes("seiri/activation-state.json");
    let mut value: serde_json::Value = serde_json::from_slice(&state).unwrap();
    value["files"][0]["baseline"]["record"] = serde_json::json!("../../outside");
    f.file(
        "seiri/activation-state.json",
        serde_json::to_vec(&value).unwrap(),
    );
    assert!(f.draft("a").plan.is_none());
    assert_eq!(f.bytes("claude/commands/check.md"), b"source");
}

#[test]
fn pending_recovery_blocks_plan_and_preserves_a_completed_state() {
    let f = Fixture::new();
    f.profile("a", "commands=['check']");
    f.file("seiri/library/commands/check.md", "source");
    let id = f.apply("a");
    f.file(
        "seiri/activation-pending.json",
        serde_json::to_vec(&serde_json::json!({"id":id})).unwrap(),
    );
    let draft = f.draft("a");
    assert!(draft.view.recovery_required && draft.plan.is_none());
    activation_apply::recover(&f.0.join("seiri"), &f.0.join("claude"), true).unwrap();
    assert!(f.draft("a").plan.is_some());
}

const SETTINGS: &str =
    "{\r\n  \"env\": {\"TOKEN\": \"secret-value\"},\r\n  \"model\": \"opus\"\r\n}\r\n";

#[test]
fn settings_overlay_switches_and_returns_byte_identical() {
    let f = Fixture::new();
    f.profile(
        "a",
        "[settings.claude]\nmodel='sonnet'\nalwaysThinkingEnabled=true",
    );
    f.profile(
        "b",
        "[settings.claude]\nlanguage='Deutsch'\noutputStyle='Explanatory'",
    );
    f.profile("empty", "");
    f.file("claude/settings.json", SETTINGS);
    let draft = f.draft("a");
    let shown = serde_json::to_string(&draft.view).unwrap();
    assert!(!shown.contains("secret-value") && !shown.contains("TOKEN"));
    assert_eq!(draft.view.settings.len(), 2);
    f.apply("a");
    let a = f.bytes("claude/settings.json");
    let value: serde_json::Value = serde_json::from_slice(&a).unwrap();
    assert_eq!(value["model"], "sonnet");
    assert_eq!(value["env"]["TOKEN"], "secret-value");
    f.apply("b");
    f.apply("a");
    assert_eq!(f.bytes("claude/settings.json"), a);
    f.apply("empty");
    assert_eq!(f.bytes("claude/settings.json"), SETTINGS.as_bytes());
    assert!(f.draft("empty").view.changes.is_empty());
}

#[test]
fn settings_changed_by_claude_survive_and_block_only_undo() {
    let f = Fixture::new();
    f.profile("a", "[settings.claude]\nmodel='sonnet'");
    f.profile("empty", "");
    f.file("claude/settings.json", SETTINGS);
    let id = f.apply("a");
    let edited = String::from_utf8(f.bytes("claude/settings.json"))
        .unwrap()
        .replace("\"sonnet\"", "\"haiku\"");
    f.file("claude/settings.json", &edited);
    assert_eq!(f.undo(&id), Err(ActivationError::Conflict));
    let draft = f.draft("empty");
    assert_eq!(draft.view.settings[0].action, "released");
    assert!(draft.view.settings[0].changed_outside);
    f.apply("empty");
    assert_eq!(f.bytes("claude/settings.json"), edited.as_bytes());
}

#[test]
fn settings_undo_restores_the_file_and_an_absent_file_is_removed_again() {
    let f = Fixture::new();
    f.profile("a", "[settings.claude]\nmodel='sonnet'");
    f.profile("empty", "");
    f.file("claude/settings.json", SETTINGS);
    let id = f.apply("a");
    f.undo(&id).unwrap();
    assert_eq!(f.bytes("claude/settings.json"), SETTINGS.as_bytes());
    fs::remove_file(f.0.join("claude/settings.json")).unwrap();
    f.apply("a");
    assert_eq!(
        f.bytes("claude/settings.json"),
        b"{\n  \"model\": \"sonnet\"\n}\n"
    );
    f.apply("empty");
    assert!(!f.0.join("claude/settings.json").exists());
}

#[test]
fn unsafe_settings_keys_and_files_block_with_their_own_message() {
    let f = Fixture::new();
    f.profile("hooks", "[settings.claude]\nhooks={}");
    f.profile("a", "[settings.claude]\nmodel='sonnet'");
    let blockers = f.draft("hooks").view.blockers;
    assert_eq!(blockers, [ActivationError::SettingsKey.to_string()]);
    for bad in ["[]", "{\"model\": 1, \"model\": 2}", "{// x\n}"] {
        f.file("claude/settings.json", bad);
        let draft = f.draft("a");
        assert!(draft.plan.is_none());
        assert_eq!(
            draft.view.blockers,
            [ActivationError::SettingsFile.to_string()]
        );
        assert!(draft.view.settings.is_empty());
        assert_eq!(f.bytes("claude/settings.json"), bad.as_bytes());
    }
}

#[test]
fn regression_claude_skill_copy_switch_a_b_a() {
    let f = Fixture::new();
    fs::create_dir_all(f.0.join("claude/skills")).unwrap();
    f.profile("a", "skills=['alpha']");
    f.profile("b", "skills=['beta']");
    f.file("seiri/library/skills/alpha/SKILL.md", "# Alpha");
    f.file("seiri/library/skills/beta/SKILL.md", "# Beta");
    f.file("seiri/library/skills/alpha/support.txt", "support\r\n");
    f.apply("a");
    let before = [
        f.bytes("claude/skills/alpha/SKILL.md"),
        f.bytes("claude/skills/alpha/support.txt"),
    ];
    f.apply("b");
    assert!(f.0.join("claude/skills/alpha").is_dir());
    assert_eq!(
        fs::read_dir(f.0.join("claude/skills/alpha"))
            .unwrap()
            .count(),
        0
    );
    let preview = seiri_core::activation::preview(
        &ProfileStore::new(f.0.join("seiri")),
        &f.0.join("seiri"),
        &f.0.join("claude"),
        "a",
    )
    .unwrap();
    assert_eq!(
        preview.rows[0].status,
        seiri_core::activation::Status::Create
    );
    f.apply("a");
    assert_eq!(
        before,
        [
            f.bytes("claude/skills/alpha/SKILL.md"),
            f.bytes("claude/skills/alpha/support.txt")
        ]
    );
}

#[test]
fn claude_skill_copy_undo_then_reapply() {
    let f = Fixture::new();
    f.profile("a", "skills=['alpha']");
    f.file("seiri/library/skills/alpha/SKILL.md", "# Alpha");
    f.file("seiri/library/skills/alpha/support.txt", "support");
    let id = f.apply("a");
    let before = [
        f.bytes("claude/skills/alpha/SKILL.md"),
        f.bytes("claude/skills/alpha/support.txt"),
    ];
    f.undo(&id).unwrap();
    assert_eq!(
        fs::read_dir(f.0.join("claude/skills/alpha"))
            .unwrap()
            .count(),
        0
    );
    let preview = seiri_core::activation::preview(
        &ProfileStore::new(f.0.join("seiri")),
        &f.0.join("seiri"),
        &f.0.join("claude"),
        "a",
    )
    .unwrap();
    assert_eq!(
        preview.rows[0].status,
        seiri_core::activation::Status::Create
    );
    f.apply("a");
    assert_eq!(
        before,
        [
            f.bytes("claude/skills/alpha/SKILL.md"),
            f.bytes("claude/skills/alpha/support.txt")
        ]
    );
}

#[test]
fn claude_invalid_skill_targets_still_block() {
    use seiri_core::activation::{self, Reason, Status};
    for case in ["nonempty", "file", "link"] {
        let f = Fixture::new();
        f.profile("a", "skills=['alpha']");
        f.file("seiri/library/skills/alpha/SKILL.md", "# Alpha");
        let target = f.0.join("claude/skills/alpha");
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        match case {
            "nonempty" => f.file("claude/skills/alpha/foreign", "foreign"),
            "file" => fs::write(&target, "foreign").unwrap(),
            _ => {
                let outside = f.0.join("outside");
                fs::create_dir(&outside).unwrap();
                #[cfg(unix)]
                std::os::unix::fs::symlink(&outside, &target).unwrap();
                #[cfg(windows)]
                if std::os::windows::fs::symlink_dir(&outside, &target).is_err() {
                    continue;
                }
            }
        }
        let preview = activation::preview(
            &ProfileStore::new(f.0.join("seiri")),
            &f.0.join("seiri"),
            &f.0.join("claude"),
            "a",
        )
        .unwrap();
        assert_eq!(preview.rows[0].status, Status::Blocked, "{case}");
        assert_eq!(
            preview.rows[0].reason,
            Some(Reason::TargetUnavailable),
            "{case}"
        );
    }
}

#[test]
fn deleted_managed_skill_undo_restores_previous_state() {
    let f = Fixture::new();
    f.profile("empty", "");
    f.profile("a", "skills=['alpha']");
    f.file("seiri/library/skills/alpha/SKILL.md", "alpha");
    f.apply("empty");
    let state = f.bytes("seiri/activation-state.json");
    let id = f.apply("a");
    fs::remove_file(f.0.join("claude/skills/alpha/SKILL.md")).unwrap();
    f.undo(&id).unwrap();
    assert_eq!(f.bytes("seiri/activation-state.json"), state);
    assert_eq!(
        fs::read_dir(f.0.join("claude/skills/alpha"))
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn deleted_managed_skill_can_be_dropped_when_switching_profiles() {
    let f = Fixture::new();
    f.profile("a", "skills=['alpha']");
    f.profile("b", "skills=['beta']");
    f.file("seiri/library/skills/alpha/SKILL.md", "alpha");
    f.file("seiri/library/skills/beta/SKILL.md", "beta");
    f.apply("a");
    fs::remove_file(f.0.join("claude/skills/alpha/SKILL.md")).unwrap();
    let draft = f.draft("b");
    assert!(draft.view.blockers.is_empty(), "{:?}", draft.view.blockers);
    draft
        .plan
        .unwrap()
        .apply(
            &ProfileStore::new(f.0.join("seiri")),
            &f.0.join("seiri"),
            &f.0.join("claude"),
            true,
        )
        .unwrap();
    assert!(!f.0.join("claude/skills/alpha/SKILL.md").exists());
    assert_eq!(f.bytes("claude/skills/beta/SKILL.md"), b"beta");
    let state = String::from_utf8(f.bytes("seiri/activation-state.json")).unwrap();
    assert!(!state.contains("alpha"));
}

#[test]
fn managed_skill_real_drift_and_deleted_kept_skill_block() {
    const MESSAGE: &str = "A file that Seiri manages was changed or removed outside Seiri, and Seiri does not overwrite it. Restore the file, or choose a profile without it, then refresh the preview.";
    let f = Fixture::new();
    f.profile("a", "skills=['alpha']");
    f.profile("empty", "");
    f.file("seiri/library/skills/alpha/SKILL.md", "alpha");
    let id = f.apply("a");
    let state = f.bytes("seiri/activation-state.json");
    f.file("claude/skills/alpha/SKILL.md", "external");
    assert_eq!(f.undo(&id), Err(ActivationError::Conflict));
    let draft = f.draft("empty");
    assert!(draft.plan.is_none());
    assert_eq!(draft.view.blockers, [MESSAGE]);
    assert_eq!(f.bytes("claude/skills/alpha/SKILL.md"), b"external");
    assert_eq!(f.bytes("seiri/activation-state.json"), state);
    fs::remove_file(f.0.join("claude/skills/alpha/SKILL.md")).unwrap();
    let draft = f.draft("a");
    assert!(draft.plan.is_none());
    assert_eq!(draft.view.blockers, [MESSAGE]);
    assert!(!f.0.join("claude/skills/alpha/SKILL.md").exists());
    assert_eq!(f.bytes("seiri/activation-state.json"), state);
}
