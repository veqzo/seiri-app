//! Setup summary for the first-run screen (meta repo: docs/p1-first-run.md).
//! It counts inventory candidates and returns no path.

use crate::adapters::{Detection, Inventory, IssueKind, ItemKind, RootStatus};
use serde::Serialize;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Root {
    Present,
    Missing,
    Rejected,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Setup {
    pub binary: bool,
    pub root: Root,
    pub instructions: usize,
    pub skills: usize,
    pub agents: usize,
    pub commands: usize,
    pub issues: usize,
}

pub fn summarize(detection: &Detection, inventory: &Inventory) -> Setup {
    let count = |kind| {
        inventory
            .items
            .iter()
            .filter(|item| item.kind == kind)
            .count()
    };
    Setup {
        binary: detection.binary.is_some(),
        root: match detection.config_root {
            RootStatus::Present => Root::Present,
            RootStatus::Missing => Root::Missing,
            RootStatus::Rejected => Root::Rejected,
        },
        instructions: count(ItemKind::Instructions),
        skills: count(ItemKind::Skill),
        agents: count(ItemKind::Agent),
        commands: count(ItemKind::Command),
        // A loose file in skills/ is not a skill and not a problem.
        issues: inventory
            .issues
            .iter()
            .filter(|issue| issue.kind != IssueKind::LooseSkillFile)
            .count(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::{InventoryIssue, InventoryItem};
    use crate::profiles::AgentId;
    use std::path::PathBuf;

    fn item(kind: ItemKind, path: &str) -> InventoryItem {
        InventoryItem {
            kind,
            relative_path: PathBuf::from(path),
        }
    }

    #[test]
    fn counts_items_by_kind_and_hides_the_binary_path() {
        let detection = Detection {
            agent: AgentId::Claude,
            binary: Some(PathBuf::from("/opt/bin/claude")),
            config_root: RootStatus::Present,
        };
        let inventory = Inventory {
            root_status: RootStatus::Present,
            items: vec![
                item(ItemKind::Instructions, "CLAUDE.md"),
                item(ItemKind::Skill, "skills/a/SKILL.md"),
                item(ItemKind::Skill, "skills/b/SKILL.md"),
                item(ItemKind::Agent, "agents/r.md"),
                item(ItemKind::Command, "commands/c.md"),
            ],
            issues: vec![InventoryIssue {
                relative_path: PathBuf::from("skills/x"),
                kind: IssueKind::MissingSkillManifest,
            }],
        };
        let setup = summarize(&detection, &inventory);
        assert_eq!(
            setup,
            Setup {
                binary: true,
                root: Root::Present,
                instructions: 1,
                skills: 2,
                agents: 1,
                commands: 1,
                issues: 1,
            }
        );
        let json = serde_json::to_string(&setup).unwrap_or_default();
        assert!(!json.contains("opt"));
    }

    #[test]
    fn a_loose_skills_file_is_not_counted_as_an_issue() {
        let detection = Detection {
            agent: AgentId::Claude,
            binary: None,
            config_root: RootStatus::Present,
        };
        let inventory = Inventory {
            root_status: RootStatus::Present,
            items: Vec::new(),
            issues: vec![
                InventoryIssue {
                    relative_path: PathBuf::from("skills/LICENSE.md"),
                    kind: IssueKind::LooseSkillFile,
                },
                InventoryIssue {
                    relative_path: PathBuf::from("skills/x"),
                    kind: IssueKind::MissingSkillManifest,
                },
            ],
        };
        assert_eq!(summarize(&detection, &inventory).issues, 1);
    }

    #[test]
    fn a_missing_root_has_no_items() {
        let detection = Detection {
            agent: AgentId::Claude,
            binary: None,
            config_root: RootStatus::Missing,
        };
        let inventory = Inventory {
            root_status: RootStatus::Missing,
            items: Vec::new(),
            issues: Vec::new(),
        };
        let setup = summarize(&detection, &inventory);
        assert!(!setup.binary);
        assert_eq!(setup.root, Root::Missing);
        assert_eq!(setup.skills + setup.agents + setup.commands, 0);
    }
}
