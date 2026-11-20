//! Read-only Claude activation comparisons. No keyring or mutation authority.
use crate::{
    activation_apply::SkillLinks,
    library::{collect_skill, Kind, LibraryError, StagedEntry},
    profile_store::ProfileStore,
    profiles::{AgentId, Scope},
    safe_fs,
};
use cap_std::fs::Dir;
use serde::Serialize;
use std::{io, path::Path};

const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_ENTRIES: usize = 4096;
const MAX_ROWS: usize = 512;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Create,
    Unchanged,
    Replace,
    Blocked,
    Deferred,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Reason {
    SourceUnavailable,
    TargetUnavailable,
    InstructionSections,
    McpInPlan,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewRow {
    pub kind: &'static str,
    pub name: String,
    pub target: String,
    pub status: Status,
    pub reason: Option<Reason>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub profile: String,
    pub rows: Vec<PreviewRow>,
    pub tool_rules_deferred: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PreviewError {
    ProfileUnavailable,
    UnsupportedProfile,
    Limit,
}
impl std::fmt::Display for PreviewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::ProfileUnavailable => "The saved profile is unavailable. Close the preview and reload profiles.",
            Self::UnsupportedProfile => "Preview supports global profiles targeting Claude Code alone. Choose a supported profile.",
            Self::Limit => "The preview exceeded its file, size or item limit. Reduce the profile contents and retry.",
        })
    }
}
impl std::error::Error for PreviewError {}

/// Only native callers choose roots. IPC must never accept these paths.
pub fn preview(
    store: &ProfileStore,
    seiri_root: &Path,
    claude_root: &Path,
    name: &str,
) -> Result<Preview, PreviewError> {
    let document = store
        .load(name)
        .map_err(|_| PreviewError::ProfileUnavailable)?;
    let profile = document.summary();
    if profile.scope != Scope::Global || profile.targets != [AgentId::Claude] {
        return Err(PreviewError::UnsupportedProfile);
    }
    if profile.skills.len()
        + profile.agents.len()
        + profile.commands.len()
        + profile.mcp.len()
        + usize::from(profile.instructions.is_some())
        > MAX_ROWS
    {
        return Err(PreviewError::Limit);
    }
    let tool_rules_deferred = document.has_tool_rules();
    let mut result = Preview {
        profile: profile.name.clone(),
        rows: Vec::new(),
        tool_rules_deferred,
    };
    // Retain failed opens as row-level blockers. No absent directory is created.
    let source = safe_fs::open_root(&seiri_root.join("library"));
    let target = safe_fs::open_root(claude_root);
    let mut budget = Budget::default();
    // A Seiri skill link is compared with its snapshot, not followed in place.
    let links = SkillLinks::new(seiri_root, claude_root);
    for (kind, names, folder) in [
        (Kind::Skill, &profile.skills, "skills"),
        (Kind::Agent, &profile.agents, "agents"),
        (Kind::Command, &profile.commands, "commands"),
    ] {
        for name in names {
            let relative = if kind == Kind::Skill {
                format!("{folder}/{name}")
            } else {
                format!("{folder}/{name}.md")
            };
            let snapshot = (kind == Kind::Skill)
                .then(|| links.snapshot(name))
                .flatten()
                .map(|id| safe_fs::open_root(&seiri_root.join("active").join(id)));
            let mut row = compare(
                kind,
                name,
                &relative,
                &relative,
                &source,
                snapshot.as_ref().unwrap_or(&target),
                &mut budget,
                snapshot.is_none(),
            )?;
            if snapshot.is_some() {
                row.target = format!("~/.claude/{relative}/ (link)");
            }
            push_row(&mut result, row)?;
        }
    }
    if let Some(name) = &profile.instructions {
        push_row(
            &mut result,
            compare(
                Kind::Instructions,
                name,
                &format!("instructions/{name}.md"),
                "CLAUDE.md",
                &source,
                &target,
                &mut budget,
                false,
            )?,
        )?;
    }
    for name in &profile.mcp {
        let bytes = source
            .as_ref()
            .ok()
            .and_then(|root| {
                safe_fs::read(
                    root,
                    &Path::new("mcp").join(format!("{name}.json")),
                    256 * 1024,
                )
                .ok()
            })
            .map(zeroize::Zeroizing::new);
        if let Some(bytes) = &bytes {
            budget.bytes += bytes.len();
            budget.entries += 1;
            if budget.bytes > MAX_BYTES || budget.entries > MAX_ENTRIES {
                return Err(PreviewError::Limit);
            }
        }
        let valid = bytes
            .as_ref()
            .is_some_and(|bytes| crate::mcp::summary_from_bytes(name, bytes).is_ok());
        push_row(
            &mut result,
            PreviewRow {
                kind: "mcp",
                name: name.clone(),
                target: "~/.claude.json · mcpServers".into(),
                status: if valid {
                    Status::Deferred
                } else {
                    Status::Blocked
                },
                reason: Some(if valid {
                    Reason::McpInPlan
                } else {
                    Reason::SourceUnavailable
                }),
            },
        )?;
    }
    Ok(result)
}

fn push_row(preview: &mut Preview, row: PreviewRow) -> Result<(), PreviewError> {
    if preview.rows.len() >= MAX_ROWS {
        return Err(PreviewError::Limit);
    }
    preview.rows.push(row);
    Ok(())
}

#[derive(Default)]
pub(crate) struct Budget {
    pub(crate) bytes: usize,
    pub(crate) entries: usize,
}
impl Budget {
    fn check(&self) -> Result<(), LibraryError> {
        if self.bytes > MAX_BYTES || self.entries > MAX_ENTRIES {
            Err(LibraryError::Limit)
        } else {
            Ok(())
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn compare(
    kind: Kind,
    name: &str,
    source_path: &str,
    target_path: &str,
    source: &io::Result<Dir>,
    target: &io::Result<Dir>,
    budget: &mut Budget,
    empty_target_is_missing: bool,
) -> Result<PreviewRow, PreviewError> {
    let mut row = PreviewRow {
        kind: kind.as_str(),
        name: name.into(),
        target: format!(
            "~/.claude/{target_path}{}",
            if kind == Kind::Skill { "/" } else { "" }
        ),
        status: Status::Blocked,
        reason: Some(Reason::SourceUnavailable),
    };
    let mut source_files = match snapshot(source, Path::new(source_path), kind, budget) {
        Ok(files) => files,
        Err(LibraryError::Limit) => return Err(PreviewError::Limit),
        Err(_) => return Ok(row),
    };
    if kind == Kind::Instructions {
        for (_, bytes) in &mut source_files {
            if let Some(bytes) = bytes {
                match crate::instruction_sections::render(bytes, AgentId::Claude) {
                    Ok(rendered) => *bytes = rendered,
                    Err(_) => {
                        row.reason = Some(Reason::InstructionSections);
                        return Ok(row);
                    }
                }
            }
        }
    }
    match snapshot_inner(
        target,
        Path::new(target_path),
        kind,
        budget,
        empty_target_is_missing,
    ) {
        Ok(files) => {
            if kind == Kind::Instructions && has_sections(&files) {
                row.reason = Some(Reason::InstructionSections);
            } else {
                row.status = if files == source_files {
                    Status::Unchanged
                } else {
                    Status::Replace
                };
                row.reason = None;
            }
        }
        Err(LibraryError::Missing) => {
            row.status = Status::Create;
            row.reason = None;
        }
        Err(LibraryError::Limit) => return Err(PreviewError::Limit),
        Err(_) => row.reason = Some(Reason::TargetUnavailable),
    }
    Ok(row)
}

pub(crate) fn has_sections(files: &[StagedEntry]) -> bool {
    files.iter().any(|(_, bytes)| {
        bytes
            .as_ref()
            .is_some_and(|bytes| crate::instruction_sections::contains_reserved_marker(bytes))
    })
}

pub(crate) fn snapshot(
    root: &io::Result<Dir>,
    path: &Path,
    kind: Kind,
    budget: &mut Budget,
) -> Result<Vec<StagedEntry>, LibraryError> {
    snapshot_inner(root, path, kind, budget, false)
}

fn snapshot_inner(
    root: &io::Result<Dir>,
    path: &Path,
    kind: Kind,
    budget: &mut Budget,
    empty_target_is_missing: bool,
) -> Result<Vec<StagedEntry>, LibraryError> {
    // Apply the pre-open guard to bundle roots as well as individual file reads.
    if path.components().any(|part| match part {
        std::path::Component::Normal(name) => {
            !name.to_str().is_some_and(safe_fs::permitted_component)
        }
        _ => true,
    }) {
        return Err(LibraryError::Invalid);
    }
    let map = |error: &io::Error| match error.kind() {
        io::ErrorKind::NotFound => LibraryError::Missing,
        io::ErrorKind::FileTooLarge => LibraryError::Limit,
        _ => LibraryError::Unavailable,
    };
    let root = root.as_ref().map_err(map)?;
    let mut files = if kind == Kind::Skill {
        let dir = safe_fs::open_dir(root, path).map_err(|e| map(&e))?;
        let mut files = Vec::new();
        let mut count = 0;
        let collected = collect_skill(
            &dir,
            Path::new(""),
            0,
            &mut count,
            &mut budget.bytes,
            &mut files,
        );
        // Rejected bundles still consume the entries and bytes already examined.
        budget.entries += count;
        budget.check()?;
        collected.map_err(|error| {
            if error == LibraryError::Missing {
                LibraryError::Invalid
            } else {
                error
            }
        })?;
        if empty_target_is_missing && count == 0 {
            return Err(LibraryError::Missing);
        }
        // Validate the already budgeted descriptor, with no second content read.
        let descriptor = files
            .iter()
            .find(|(path, _)| path == Path::new("SKILL.md"))
            .and_then(|(_, bytes)| bytes.as_deref())
            .ok_or(LibraryError::Invalid)?;
        std::str::from_utf8(descriptor).map_err(|_| LibraryError::Invalid)?;
        files
    } else {
        let bytes = safe_fs::read(root, path, 256 * 1024).map_err(|e| map(&e))?;
        budget.bytes += bytes.len();
        budget.entries += 1;
        budget.check()?;
        std::str::from_utf8(&bytes).map_err(|_| LibraryError::Invalid)?;
        vec![("".into(), Some(bytes))]
    };
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}
