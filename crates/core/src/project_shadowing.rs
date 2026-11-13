//! Shadowing warnings for a project plan ([ADR 0027]). Reads names and top-level keys
//! only and never returns a value. Warnings never block the plan.
use crate::safe_fs;
use cap_std::fs::Dir;
use serde::de::IgnoredAny;
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::Path,
};
use zeroize::Zeroizing;

const MAX_SETTINGS: usize = 256 * 1024;

/// The selected project items, by the names Claude Code uses.
pub(crate) struct ProjectItems<'a> {
    pub skills: &'a [String],
    pub agents: &'a [String],
    pub settings: &'a [String],
}

pub(crate) fn warnings(claude: &Path, project: &Path, items: &ProjectItems) -> Vec<String> {
    let mut warnings = Vec::new();
    let claude = safe_fs::open_root(claude);
    let personal = |folder: &str, file: &dyn Fn(&str) -> String, name: &str| {
        claude
            .as_ref()
            .ok()
            .and_then(|root| safe_fs::open_dir(root, Path::new(folder)).ok())
            .is_some_and(|dir| exists(&dir, &file(name)))
    };
    for name in items.skills {
        if personal("skills", &|name| name.to_owned(), name) {
            warnings.push(format!(
                "The personal skill `{name}` wins over the project skill of the same name."
            ));
        }
    }
    for name in items.agents {
        if personal("agents", &|name| format!("{name}.md"), name) {
            warnings.push(format!(
                "The project subagent `{name}` hides the personal subagent of the same name."
            ));
        }
    }
    if items.settings.is_empty() {
        return warnings;
    }
    let sources = [
        (
            "`.claude/settings.json` of the project",
            safe_fs::open_root(project).and_then(|root| {
                safe_fs::open_dir(&root, Path::new(".claude")).and_then(|dir| keys(&dir))
            }),
        ),
        (
            "`~/.claude/settings.json`",
            claude
                .as_ref()
                .map_err(|error| io::Error::from(error.kind()))
                .and_then(keys),
        ),
    ];
    for (source, keys) in sources {
        match keys {
            Ok(keys) => {
                for key in items.settings.iter().filter(|key| keys.contains(*key)) {
                    warnings.push(format!(
                        "The project setting `{key}` overrides the same key in {source}."
                    ));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => warnings.push(format!(
                "Seiri could not read {source}, so it cannot check it for overridden settings."
            )),
        }
    }
    warnings
}

fn exists(dir: &Dir, name: &str) -> bool {
    dir.symlink_metadata(name).is_ok()
}

/// Top-level keys of `settings.json` in `dir`. A file that is not a JSON object has none.
fn keys(dir: &Dir) -> io::Result<BTreeSet<String>> {
    let bytes = Zeroizing::new(safe_fs::read(
        dir,
        Path::new("settings.json"),
        MAX_SETTINGS,
    )?);
    // `IgnoredAny` skips the values, so no settings value is copied into memory.
    if let Ok(map) = serde_json::from_slice::<BTreeMap<String, IgnoredAny>>(&bytes) {
        return Ok(map.into_keys().collect());
    }
    serde_json::from_slice::<IgnoredAny>(&bytes)
        .map(|_| BTreeSet::new())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "settings.json"))
}

#[cfg(test)]
mod tests {
    use super::{warnings, ProjectItems};
    use std::{fs, path::PathBuf};

    fn root(name: &str) -> PathBuf {
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("seiri-shadowing-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("claude/skills/review")).unwrap();
        fs::create_dir_all(root.join("claude/agents")).unwrap();
        fs::create_dir_all(root.join("app/.claude")).unwrap();
        root
    }

    fn names(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn each_rule_warns_with_names_only() {
        let root = root("rules");
        fs::write(root.join("claude/agents/tester.md"), "x").unwrap();
        fs::write(
            root.join("claude/settings.json"),
            r#"{"model":"secret-value-user"}"#,
        )
        .unwrap();
        fs::write(
            root.join("app/.claude/settings.json"),
            r#"{"model":"secret-value-team","language":"x"}"#,
        )
        .unwrap();
        let (skills, agents, settings) = (
            names(&["review", "other"]),
            names(&["tester", "fresh"]),
            names(&["model", "outputStyle"]),
        );
        let items = ProjectItems {
            skills: &skills,
            agents: &agents,
            settings: &settings,
        };
        let found = warnings(&root.join("claude"), &root.join("app"), &items);
        assert_eq!(found.len(), 4, "{found:?}");
        assert!(found[0].contains("`review`") && found[1].contains("`tester`"));
        assert!(found[2].contains("`model`") && found[2].contains("of the project"));
        assert!(found[3].contains("`~/.claude/settings.json`"));
        assert!(found.iter().all(|text| !text.contains("secret-value")));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn missing_files_give_no_warning_and_bad_json_says_so() {
        let root = root("missing");
        let settings = names(&["model"]);
        let items = ProjectItems {
            skills: &[],
            agents: &[],
            settings: &settings,
        };
        assert!(warnings(&root.join("claude"), &root.join("app"), &items).is_empty());
        fs::write(root.join("claude/settings.json"), "{not json").unwrap();
        let found = warnings(&root.join("claude"), &root.join("app"), &items);
        assert_eq!(found.len(), 1);
        assert!(found[0].starts_with("Seiri could not read"));
        fs::remove_dir_all(root).unwrap();
    }
}
