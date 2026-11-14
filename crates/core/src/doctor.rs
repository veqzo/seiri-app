//! Read-only Doctor checks (meta repo: docs/p1-doctor.md). No writes, no CLI,
//! no keyring. Agent-folder content is read only through `safe_fs`.

use crate::adapters::{Detection, Inventory, IssueKind, ItemKind, RootStatus};
use crate::library::{Kind, LibraryStore};
use crate::profile_store::ProfileStore;
use crate::safe_fs;
use crate::token_estimate;
use serde::Serialize;
use std::collections::BTreeMap;
use std::io;
use std::path::Path;

/// Files above this size are reported, not parsed.
pub const MAX_FILE_BYTES: usize = 256 * 1024;
/// DESIGN.md 6.4: "empfohlen unter 2.000".
pub const LARGE_INSTRUCTIONS_TOKENS: usize = 2000;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Severity {
    Error,
    Warning,
    Info,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Rule {
    BinaryMissing,
    ConfigRoot,
    BrokenLink,
    Inventory,
    LooseSkillFile,
    FrontMatter,
    DuplicateName,
    LargeInstructions,
    StaleReference,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub severity: Severity,
    pub rule: Rule,
    pub subject: String,
    /// Relative to the config root, or `profiles/<name>.toml`.
    pub locations: Vec<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub findings: Vec<Finding>,
    pub files_read: usize,
    pub profiles_checked: usize,
}

impl Report {
    fn push(&mut self, severity: Severity, rule: Rule, subject: &str, locations: Vec<String>) {
        self.findings.push(Finding {
            severity,
            rule,
            subject: subject.to_owned(),
            locations,
        });
    }
}

/// Claude Code rules. `claude` is the trusted config root of `inventory`.
pub(crate) fn claude(
    claude: &Path,
    store: &ProfileStore,
    detection: &Detection,
    inventory: &Inventory,
) -> Report {
    let mut report = Report::default();
    if detection.binary.is_none() {
        report.push(Severity::Error, Rule::BinaryMissing, "claude", vec![]);
    }
    match inventory.root_status {
        RootStatus::Present => check_files(claude, inventory, &mut report),
        RootStatus::Missing => report.push(Severity::Info, Rule::ConfigRoot, "missing", vec![]),
        RootStatus::Rejected => report.push(Severity::Error, Rule::ConfigRoot, "rejected", vec![]),
    }
    check_profiles(store, &mut report);
    report.findings.sort();
    report
}

fn check_files(claude: &Path, inventory: &Inventory, report: &mut Report) {
    for issue in &inventory.issues {
        let location = display(&issue.relative_path);
        if issue.kind == IssueKind::LinkOrReparsePoint {
            // Link metadata only. A working link is not a finding.
            match link_state(&claude.join(&issue.relative_path)) {
                LinkState::Working => {}
                LinkState::Broken => report.push(
                    Severity::Error,
                    Rule::BrokenLink,
                    &location,
                    vec![location.clone()],
                ),
                LinkState::NotResolved => report.push(
                    Severity::Warning,
                    Rule::Inventory,
                    &location,
                    vec![location.clone()],
                ),
            }
        } else if issue.kind == IssueKind::LooseSkillFile {
            report.push(
                Severity::Info,
                Rule::LooseSkillFile,
                &location,
                vec![location.clone()],
            );
        } else {
            report.push(
                Severity::Warning,
                Rule::Inventory,
                &location,
                vec![location.clone()],
            );
        }
    }
    let root = match safe_fs::open_root(claude) {
        Ok(root) => root,
        Err(_) => {
            report.push(Severity::Error, Rule::ConfigRoot, "rejected", vec![]);
            return;
        }
    };
    let mut names: BTreeMap<(Kind, String), Vec<String>> = BTreeMap::new();
    for item in &inventory.items {
        let location = display(&item.relative_path);
        let text = match safe_fs::read(&root, &item.relative_path, MAX_FILE_BYTES) {
            Ok(bytes) => {
                report.files_read += 1;
                String::from_utf8_lossy(&bytes).into_owned()
            }
            Err(_) => {
                report.push(
                    Severity::Warning,
                    Rule::Inventory,
                    &location,
                    vec![location.clone()],
                );
                continue;
            }
        };
        let kind = match item.kind {
            ItemKind::Instructions => {
                if token_estimate::tokens(text.chars().count()) > LARGE_INSTRUCTIONS_TOKENS {
                    report.push(
                        Severity::Info,
                        Rule::LargeInstructions,
                        &location,
                        vec![location.clone()],
                    );
                }
                continue;
            }
            ItemKind::Command => continue,
            ItemKind::Skill => Kind::Skill,
            ItemKind::Agent => Kind::Agent,
        };
        let name = match front_matter(&text) {
            FrontMatter::Present(Some(name)) => name,
            FrontMatter::Present(None) => fallback_name(&item.relative_path, kind),
            FrontMatter::Absent | FrontMatter::Unclosed => {
                report.push(
                    Severity::Warning,
                    Rule::FrontMatter,
                    &location,
                    vec![location.clone()],
                );
                fallback_name(&item.relative_path, kind)
            }
        };
        names.entry((kind, name)).or_default().push(location);
    }
    for ((_, name), locations) in names {
        if locations.len() > 1 {
            report.push(Severity::Warning, Rule::DuplicateName, &name, locations);
        }
    }
}

fn check_profiles(store: &ProfileStore, report: &mut Report) {
    let Ok(listing) = store.list() else {
        report.push(
            Severity::Warning,
            Rule::StaleReference,
            "profiles",
            vec!["profiles".into()],
        );
        return;
    };
    let library: LibraryStore = store.library();
    for profile in &listing.profiles {
        report.profiles_checked += 1;
        let references = profile.references();
        let selected = [
            (Kind::Mcp, &references.mcp),
            (Kind::Skill, &references.skills),
            (Kind::Agent, &references.agents),
            (Kind::Command, &references.commands),
        ];
        let mut missing: Vec<String> = selected
            .iter()
            .flat_map(|(kind, names)| names.iter().map(move |name| (*kind, name)))
            .chain(
                references
                    .instructions
                    .iter()
                    .map(|name| (Kind::Instructions, name)),
            )
            .filter(|(kind, name)| !library.contains(*kind, name))
            .map(|(kind, name)| format!("{}:{name}", kind.as_str()))
            .collect();
        if !missing.is_empty() {
            missing.sort();
            let mut locations = vec![format!("profiles/{}.toml", profile.name)];
            locations.append(&mut missing);
            report.push(
                Severity::Warning,
                Rule::StaleReference,
                &profile.name,
                locations,
            );
        }
    }
}

enum LinkState {
    Working,
    Broken,
    NotResolved,
}

/// Metadata of the link itself, then of its target. Never opens content.
/// A target that is not a local path is not resolved, so that Doctor never
/// connects to a network share (docs/p1-doctor.md, "Limits").
fn link_state(path: &Path) -> LinkState {
    match std::fs::read_link(path) {
        Ok(target) if is_local(&target) => {}
        _ => return LinkState::NotResolved,
    }
    match std::fs::metadata(path) {
        Ok(_) => LinkState::Working,
        Err(error) if error.kind() == io::ErrorKind::NotFound => LinkState::Broken,
        Err(_) => LinkState::NotResolved,
    }
}

#[cfg(windows)]
fn is_local(target: &Path) -> bool {
    use std::path::{Component, Prefix};
    match target.components().next() {
        Some(Component::Prefix(prefix)) => {
            matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        }
        // `\x` without a drive and relative targets stay on the link's volume.
        _ => !target.to_string_lossy().starts_with(r"\\"),
    }
}

#[cfg(not(windows))]
fn is_local(_: &Path) -> bool {
    true
}

/// Front-matter names are file content shown in the UI: cap and clean them.
const MAX_NAME_CHARS: usize = 128;

fn clean_name(value: &str) -> String {
    value
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(MAX_NAME_CHARS)
        .collect()
}

fn fallback_name(path: &Path, kind: Kind) -> String {
    let source = if kind == Kind::Skill {
        path.parent()
    } else {
        Some(path)
    };
    source
        .and_then(|path| path.file_stem())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn display(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[derive(Debug, Eq, PartialEq)]
enum FrontMatter {
    Absent,
    Unclosed,
    Present(Option<String>),
}

fn front_matter(text: &str) -> FrontMatter {
    let mut lines = text.strip_prefix('\u{feff}').unwrap_or(text).lines();
    if lines.next().map(str::trim_end) != Some("---") {
        return FrontMatter::Absent;
    }
    let mut name = None;
    for line in lines {
        if line.trim_end() == "---" {
            return FrontMatter::Present(name);
        }
        if let Some(value) = line.strip_prefix("name:") {
            let value = clean_name(value.trim().trim_matches(['"', '\'']));
            if !value.is_empty() {
                name = Some(value);
            }
        }
    }
    FrontMatter::Unclosed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn front_matter_states() {
        assert_eq!(front_matter("# Title"), FrontMatter::Absent);
        assert_eq!(front_matter("---\nname: a\n"), FrontMatter::Unclosed);
        assert_eq!(
            front_matter("\u{feff}---\r\nname: \"a\"\r\n---\r\nbody"),
            FrontMatter::Present(Some("a".into()))
        );
        assert_eq!(
            front_matter("---\ndescription: x\n---"),
            FrontMatter::Present(None)
        );
    }

    #[test]
    fn fallback_uses_the_skill_folder_or_the_file_stem() {
        assert_eq!(
            fallback_name(Path::new("skills/s/SKILL.md"), Kind::Skill),
            "s"
        );
        assert_eq!(fallback_name(Path::new("agents/a.md"), Kind::Agent), "a");
    }

    #[test]
    fn names_are_capped_and_cleaned() {
        assert_eq!(clean_name("a\u{7}b\u{202e}c"), "abc");
        assert_eq!(clean_name(&"n".repeat(500)).chars().count(), MAX_NAME_CHARS);
    }

    #[cfg(windows)]
    #[test]
    fn network_targets_are_not_local() {
        assert!(is_local(Path::new(r"C:\x")));
        assert!(is_local(Path::new(r"\\?\C:\x")));
        assert!(is_local(Path::new(r"..\x")));
        assert!(!is_local(Path::new(r"\\host\share\x")));
        assert!(!is_local(Path::new(r"\\?\UNC\host\share\x")));
        assert!(!is_local(Path::new(r"\\.\pipe\x")));
    }
}
