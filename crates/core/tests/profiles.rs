use seiri_core::profiles::{
    AgentId, ProfileDocument, ProfileError, ProfileField, Scope, MAX_PROFILE_BYTES,
};

const MINIMAL: &str = "name = 'backend'\nscope = 'global'\ntargets = ['claude']\n";

#[test]
fn creates_valid_profiles_and_applies_the_same_validation_to_creation() {
    let document = ProfileDocument::create(
        "new-profile",
        Scope::Project,
        &[AgentId::Claude, AgentId::Codex],
    )
    .unwrap();
    assert_eq!(document.summary().name, "new-profile");
    assert_eq!(document.summary().scope, Scope::Project);
    let reparsed = ProfileDocument::parse(&document.to_toml()).unwrap();
    assert_eq!(reparsed.summary(), document.summary());
    assert!(matches!(
        ProfileDocument::create("../escape", Scope::Global, &[AgentId::Claude]),
        Err(ProfileError::InvalidField(ProfileField::Name))
    ));
    assert!(matches!(
        ProfileDocument::create("new", Scope::Global, &[]),
        Err(ProfileError::InvalidField(ProfileField::Targets))
    ));
    assert!(matches!(
        ProfileDocument::create("new", Scope::Global, &[AgentId::Claude, AgentId::Claude]),
        Err(ProfileError::InvalidField(ProfileField::Targets))
    ));
    assert!(matches!(
        ProfileDocument::create("new", Scope::Global, &[AgentId::Claude; 5]),
        Err(ProfileError::InvalidField(ProfileField::Targets))
    ));
    assert!(matches!(
        ProfileDocument::create(
            &"a".repeat(MAX_PROFILE_BYTES + 1),
            Scope::Global,
            &[AgentId::Claude]
        ),
        Err(ProfileError::InvalidField(ProfileField::Name))
    ));
}

#[test]
fn target_lists_are_capped_at_the_three_agents_and_reject_duplicates() {
    let all = [AgentId::Claude, AgentId::Codex, AgentId::Antigravity];
    let mut document = ProfileDocument::create("new", Scope::Global, &all).unwrap();
    assert_eq!(document.summary().targets, all);
    let four = [all[0], all[1], all[2], all[0]];
    assert!(matches!(
        ProfileDocument::create("new", Scope::Global, &four),
        Err(ProfileError::InvalidField(ProfileField::Targets))
    ));
    let before = document.to_toml();
    for targets in [&four[..], &[AgentId::Codex, AgentId::Codex][..]] {
        assert!(matches!(
            document.set_targets(targets),
            Err(ProfileError::InvalidField(ProfileField::Targets))
        ));
    }
    assert_eq!(document.to_toml(), before);
    document.set_targets(&[AgentId::Antigravity]).unwrap();
    assert_eq!(document.summary().targets, [AgentId::Antigravity]);
}

#[test]
fn parses_minimal_profile_and_defaults_optional_references() {
    let document = ProfileDocument::parse(MINIMAL).unwrap();
    let profile = document.summary();
    assert_eq!(profile.name, "backend");
    assert_eq!(profile.scope, Scope::Global);
    assert_eq!(profile.targets, [AgentId::Claude]);
    assert!(
        profile.skills.is_empty()
            && profile.agents.is_empty()
            && profile.commands.is_empty()
            && profile.mcp.is_empty()
    );
    assert_eq!(profile.instructions, None);
}

#[test]
fn rejects_the_dropped_gemini_target() {
    let source = "name = 'backend'
scope = 'global'
targets = ['claude', 'gemini']
";
    assert!(matches!(
        ProfileDocument::parse(source),
        Err(ProfileError::InvalidField(ProfileField::Targets))
    ));
}

#[test]
fn parses_full_profile_with_foreign_settings_and_all_declared_agent_ids() {
    let source = "name = 'backend-kotlin'\nscope = 'project'\ntargets = ['claude', 'codex', 'antigravity']\nskills = ['ktor-api', 'gradle-kts']\nagents = ['reviewer']\ncommands = ['deploy']\nmcp = ['docker']\ninstructions = 'kotlin-standard'\n[settings.claude]\nmodel = 'sonnet'\nunknown_setting = { keep = true, nested = [1, 2] }\n[mcp_tools]\ndocker = ['list_containers', 'logs']\n";
    let document = ProfileDocument::parse(source).unwrap();
    assert_eq!(document.summary().scope, Scope::Project);
    assert_eq!(document.summary().targets.len(), 3);
    assert_eq!(document.summary().skills, ["ktor-api", "gradle-kts"]);
    assert_eq!(document.summary().agents, ["reviewer"]);
    assert_eq!(document.summary().commands, ["deploy"]);
    assert_eq!(document.summary().mcp, ["docker"]);
    assert_eq!(
        document.summary().instructions.as_deref(),
        Some("kotlin-standard")
    );
    assert_eq!(document.to_toml(), source);
}

#[test]
fn unchanged_and_noop_edits_preserve_exact_crlf_bytes() {
    let source = format!("# Header\r\n{}# Tail\r\n", MINIMAL.replace('\n', "\r\n"));
    let mut document = ProfileDocument::parse(&source).unwrap();
    assert_eq!(document.to_toml(), source);
    document.rename("backend").unwrap();
    assert_eq!(document.to_toml(), source);
}

#[test]
fn rename_and_duplicate_preserve_comments_settings_and_original_independence() {
    let source = "# Profile\nname = 'backend' # Keep name comment\nscope = 'global'\ntargets = ['claude']\n[settings.claude]\nunknown = 'keep-me' # Foreign setting\n";
    let original = ProfileDocument::parse(source).unwrap();
    let mut copy = original.duplicate("backend-copy").unwrap();
    assert_eq!(original.to_toml(), source);
    let rendered = copy.to_toml();
    assert!(rendered.contains("# Profile\n"));
    assert!(rendered.contains("# Keep name comment"));
    assert!(rendered.contains("unknown = 'keep-me' # Foreign setting"));
    assert_eq!(
        ProfileDocument::parse(&rendered).unwrap().summary().name,
        "backend-copy"
    );
    copy.rename("backend-other").unwrap();
    assert_eq!(copy.summary().name, "backend-other");
    assert_eq!(original.summary().name, "backend");
}

#[test]
fn invalid_rename_is_atomic_and_item_name_boundaries_match_the_contract() {
    let mut document = ProfileDocument::parse(MINIMAL).unwrap();
    for invalid in [
        "", "../x", "Upper", "a/b", "a\\b", " a", "ä", ".hidden", "-prefix", "a\0b",
    ] {
        assert_eq!(
            document.rename(invalid),
            Err(ProfileError::InvalidField(ProfileField::Name))
        );
        assert_eq!(document.to_toml(), MINIMAL);
        assert_eq!(document.summary().name, "backend");
    }
    let at_limit = "a".repeat(64);
    document.rename(&at_limit).unwrap();
    let before = document.to_toml();
    assert_eq!(
        document.rename(&"a".repeat(65)),
        Err(ProfileError::InvalidField(ProfileField::Name))
    );
    assert_eq!(document.to_toml(), before);
    document.rename("0.name-with_underscore").unwrap();
}

#[test]
fn rejects_missing_wrongly_typed_and_unsupported_required_fields() {
    for (source, field) in [
        ("scope='global'\ntargets=['claude']", ProfileField::Name),
        ("name='x'\ntargets=['claude']", ProfileField::Scope),
        ("name='x'\nscope='global'", ProfileField::Targets),
        (
            "name=42\nscope='global'\ntargets=['claude']",
            ProfileField::Name,
        ),
        (
            "name='x'\nscope='workspace'\ntargets=['claude']",
            ProfileField::Scope,
        ),
        (
            "name='x'\nscope='global'\ntargets=[]",
            ProfileField::Targets,
        ),
        (
            "name='x'\nscope='global'\ntargets='claude'",
            ProfileField::Targets,
        ),
        (
            "name='x'\nscope='global'\ntargets=['other']",
            ProfileField::Targets,
        ),
        (
            "name='x'\nscope='global'\ntargets=['claude','claude']",
            ProfileField::Targets,
        ),
        (
            "name='x'\nscope='global'\ntargets=[1]",
            ProfileField::Targets,
        ),
    ] {
        assert!(
            matches!(ProfileDocument::parse(source), Err(ProfileError::InvalidField(actual)) if actual == field)
        );
    }
    assert!(matches!(
        ProfileDocument::parse(&format!("{MINIMAL}unexpected=true")),
        Err(ProfileError::UnknownField)
    ));
}

#[test]
fn validates_optional_names_types_and_uniqueness_for_each_reference_list() {
    for field in ["skills", "agents", "commands", "mcp"] {
        for invalid in [
            "['../escape']",
            "['same','same']",
            "[1]",
            "'wrong-type'",
            "['']",
        ] {
            assert!(ProfileDocument::parse(&format!("{MINIMAL}{field}={invalid}\n")).is_err());
        }
        assert!(ProfileDocument::parse(&format!("{MINIMAL}{field}=[]\n")).is_ok());
    }
    for invalid in ["''", "'../escape'", "[]"] {
        assert!(matches!(
            ProfileDocument::parse(&format!("{MINIMAL}instructions={invalid}\n")),
            Err(ProfileError::InvalidField(ProfileField::Instructions))
        ));
    }
}

#[test]
fn accepts_inline_settings_and_rejects_invalid_overlay_shapes() {
    assert!(ProfileDocument::parse(&format!(
        "{MINIMAL}settings={{claude={{arbitrary=true}}}}\n"
    ))
    .is_ok());
    for invalid in ["[]", "'text'", "{unknown={}}", "{claude=1}", "{claude=[]}"] {
        assert!(matches!(
            ProfileDocument::parse(&format!("{MINIMAL}settings={invalid}\n")),
            Err(ProfileError::InvalidField(ProfileField::Settings))
        ));
    }
}

#[test]
fn validates_experimental_tool_lists_without_claiming_agent_support() {
    for valid in ["{}", "{docker=[]}", "{docker=['logs',' ']}"] {
        assert!(ProfileDocument::parse(&format!("{MINIMAL}mcp_tools={valid}\n")).is_ok());
    }
    for invalid in [
        "[]",
        "{'../escape'=[]}",
        "{docker=['']}",
        "{docker=['logs','logs']}",
        "{docker=[1]}",
        "{docker={}}",
    ] {
        assert!(matches!(
            ProfileDocument::parse(&format!("{MINIMAL}mcp_tools={invalid}\n")),
            Err(ProfileError::InvalidField(ProfileField::McpTools))
        ));
    }
}

#[test]
fn rejects_invalid_toml_and_returns_errors_without_input_snippets() {
    for source in [
        "name='fake-sensitive-value'\nname='again'",
        "name = [ 'fake-sensitive-value' ",
        "fake-sensitive-value = 3",
    ] {
        let error = ProfileDocument::parse(source)
            .err()
            .expect("invalid document");
        assert!(!format!("{error} {error:?}").contains("fake-sensitive-value"));
    }
}

#[test]
fn enforces_size_limit_before_parse_and_keeps_failed_growth_atomic() {
    let source = format!(
        "{MINIMAL}#{}",
        "x".repeat(MAX_PROFILE_BYTES - MINIMAL.len() - 1)
    );
    assert_eq!(source.len(), MAX_PROFILE_BYTES);
    let mut document = ProfileDocument::parse(&source).unwrap();
    assert!(matches!(
        ProfileDocument::parse(&(source.clone() + "x")),
        Err(ProfileError::TooLarge)
    ));
    assert_eq!(
        document.rename(&"a".repeat(64)),
        Err(ProfileError::TooLarge)
    );
    assert_eq!(document.to_toml(), source);
    assert_eq!(document.summary().name, "backend");
}
