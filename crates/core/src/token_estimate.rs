//! Local startup-context estimate per profile. Character based, no tokenizer, no network.
//! Rules: TOKEN_BUDGET.md "What counts in the startup context".
use crate::{
    library::{Kind, LibraryError, LibraryStore},
    profiles::ProfileSummary,
};

/// Characters per token. Calibrated on the two synthetic fixture profiles in
/// `bench/fixtures/token` against Claude Code 2.1.322 `/context` (2026-11-12).
/// Short English Markdown only; widen the sample before trusting other content.
const CHARS_PER_TOKEN: usize = 3;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TokenEstimate {
    /// Loaded at session start: instructions in full, name and description of the rest.
    pub startup: usize,
    /// Skill bodies, loaded only when a skill is called.
    pub on_call: usize,
    /// MCP servers selected. Tool schemas are known only at runtime, so they are not counted.
    pub mcp_servers: usize,
    /// Selected items that are not in the library.
    pub missing: Vec<(Kind, String)>,
}

pub(crate) fn tokens(chars: usize) -> usize {
    chars.div_ceil(CHARS_PER_TOKEN)
}

/// `name` and `description` of a Markdown front matter block, as the agent lists them.
fn listing_chars(name: &str, text: &str) -> usize {
    let mut lines = text.lines();
    if lines.next().map(str::trim_end) != Some("---") {
        return name.chars().count();
    }
    let mut description = 0;
    let mut in_description = false;
    for line in lines {
        if line.trim_end() == "---" {
            break;
        }
        if let Some(value) = line.strip_prefix("description:") {
            description += value.trim().chars().count();
            in_description = true;
        } else if in_description && line.starts_with([' ', '\t']) {
            description += line.trim().chars().count();
        } else {
            in_description = false;
        }
    }
    name.chars().count() + description
}

pub fn estimate(
    store: &LibraryStore,
    profile: &ProfileSummary,
) -> Result<TokenEstimate, LibraryError> {
    let mut result = TokenEstimate {
        mcp_servers: profile.mcp.len(),
        ..TokenEstimate::default()
    };
    let (mut startup, mut on_call) = (0usize, 0usize);
    let listed = [
        (Kind::Skill, &profile.skills),
        (Kind::Agent, &profile.agents),
        (Kind::Command, &profile.commands),
    ];
    for (kind, names) in listed {
        for name in names {
            match store.preview(kind, name) {
                Ok(text) => {
                    startup += listing_chars(name, &text);
                    if kind == Kind::Skill {
                        on_call += text.chars().count();
                    }
                }
                Err(LibraryError::Missing) => result.missing.push((kind, name.clone())),
                Err(error) => return Err(error),
            }
        }
    }
    if let Some(name) = &profile.instructions {
        match store.preview(Kind::Instructions, name) {
            Ok(text) => startup += text.chars().count(),
            Err(LibraryError::Missing) => result.missing.push((Kind::Instructions, name.clone())),
            Err(error) => return Err(error),
        }
    }
    result.startup = tokens(startup);
    result.on_call = tokens(on_call);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listing_counts_name_and_description_only() {
        let text = "---\nname: a\ndescription: abcd\n  efgh\nother: zzzz\n---\nbody body body";
        assert_eq!(listing_chars("a", text), 1 + 4 + 4);
    }

    #[test]
    fn listing_without_front_matter_counts_name() {
        assert_eq!(listing_chars("tool", "just text"), 4);
    }

    #[test]
    fn tokens_round_up() {
        assert_eq!((tokens(0), tokens(1), tokens(3), tokens(4)), (0, 1, 1, 2));
    }
}

#[cfg(test)]
mod store_tests {
    use super::*;
    use crate::profiles::{AgentId, ProfileDocument, ProfileReferences, Scope};
    use std::{fs, path::PathBuf};

    struct Root(PathBuf);
    impl Drop for Root {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn estimates_selected_items_and_reports_missing() {
        let base = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "seiri-estimate-{}",
            crate::profile_store::unique_id()
        ));
        fs::create_dir(&base).unwrap();
        let root = Root(base);
        let skill = root.0.join("library/skills/demo");
        fs::create_dir_all(&skill).unwrap();
        fs::write(
            skill.join("SKILL.md"),
            "---\nname: demo\ndescription: abcdefgh\n---\nbody body body body",
        )
        .unwrap();
        fs::create_dir_all(root.0.join("library/instructions")).unwrap();
        fs::write(root.0.join("library/instructions/main.md"), "x".repeat(40)).unwrap();
        let mut doc = ProfileDocument::create("p", Scope::Global, &[AgentId::Claude]).unwrap();
        doc.set_references(&ProfileReferences {
            skills: vec!["demo".into(), "gone".into()],
            instructions: Some("main".into()),
            mcp: vec!["srv".into()],
            ..ProfileReferences::default()
        })
        .unwrap();
        let store = LibraryStore::new(root.0.clone());
        let got = estimate(&store, doc.summary()).unwrap();
        assert_eq!(got.startup, tokens(4 + 8 + 40));
        assert_eq!(got.on_call, tokens(59));
        assert_eq!(got.mcp_servers, 1);
        assert_eq!(got.missing, vec![(Kind::Skill, "gone".to_string())]);
    }

    #[test]
    fn fixture_profiles_match_the_recorded_benchmark_within_ten_percent() {
        let bench = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bench");
        let report: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(bench.join("results/token-2026-11-12.json")).unwrap(),
        )
        .unwrap();
        for (variant, skills, agents) in [
            ("lean", vec!["commit-notes"], vec![]),
            (
                "all-on",
                vec!["commit-notes", "review-checklist"],
                vec!["fixture-reviewer"],
            ),
        ] {
            let measured = report["variants"][variant]["profile_tokens"]
                .as_u64()
                .unwrap() as f64;
            let fixture = bench.join("fixtures/token").join(variant);
            let base = std::env::temp_dir().canonicalize().unwrap().join(format!(
                "seiri-estimate-{}",
                crate::profile_store::unique_id()
            ));
            fs::create_dir(&base).unwrap();
            let root = Root(base);
            let library = root.0.join("library");
            fs::create_dir_all(library.join("instructions")).unwrap();
            fs::copy(
                fixture.join("CLAUDE.md"),
                library.join("instructions/main.md"),
            )
            .unwrap();
            for name in &skills {
                let dir = library.join("skills").join(name);
                fs::create_dir_all(&dir).unwrap();
                fs::copy(
                    fixture.join("skills").join(name).join("SKILL.md"),
                    dir.join("SKILL.md"),
                )
                .unwrap();
            }
            fs::create_dir_all(library.join("agents")).unwrap();
            for name in &agents {
                let file = format!("{name}.md");
                fs::copy(
                    fixture.join("agents").join(&file),
                    library.join("agents").join(&file),
                )
                .unwrap();
            }
            let mut doc = ProfileDocument::create("p", Scope::Global, &[AgentId::Claude]).unwrap();
            doc.set_references(&ProfileReferences {
                skills: skills.iter().map(|s| s.to_string()).collect(),
                agents: agents.iter().map(|s| s.to_string()).collect(),
                instructions: Some("main".into()),
                ..ProfileReferences::default()
            })
            .unwrap();
            let got = estimate(&LibraryStore::new(root.0.clone()), doc.summary()).unwrap();
            assert!(got.missing.is_empty(), "{variant}: {:?}", got.missing);
            let deviation = (got.startup as f64 - measured).abs() / measured;
            assert!(
                deviation <= 0.10,
                "{variant}: estimate {} vs measured {measured}",
                got.startup
            );
        }
    }
}
