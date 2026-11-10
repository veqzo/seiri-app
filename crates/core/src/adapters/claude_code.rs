//! Metadata-only inventory of verified global Claude Code paths.
//!
//! This module never opens file contents, launches a CLI or discovers a home
//! directory. Its caller supplies a trusted absolute root. Detected links are
//! rejected, including Windows reparse points. These path-based checks are not
//! a race-safe authorization mechanism for future content reads or writes.

use super::{InventoryItem, ItemKind};
use std::fs::{self, Metadata};
use std::io;
use std::path::{Component, Path, PathBuf};

/// The whole collection is omitted if this bound is exceeded.
pub const MAX_COLLECTION_ENTRIES: usize = 2048;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RootStatus {
    Missing,
    Present,
    Rejected,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum IssueKind {
    LinkOrReparsePoint,
    UnexpectedFileType,
    MissingSkillManifest,
    CollectionLimitExceeded,
    Io(io::ErrorKind),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InventoryIssue {
    pub relative_path: PathBuf,
    pub kind: IssueKind,
}

/// Candidates and diagnostics must be consumed together; rejected or unreadable
/// paths do not mean that the corresponding configuration is empty.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Inventory {
    pub root_status: RootStatus,
    pub items: Vec<InventoryItem>,
    pub issues: Vec<InventoryIssue>,
}

/// Invalid root input; no filesystem operation has been attempted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidRoot;

impl std::fmt::Display for InvalidRoot {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Expected an absolute configuration root without parent traversal")
    }
}

impl std::error::Error for InvalidRoot {}

pub struct ClaudeCodeInventory {
    root: PathBuf,
}

impl ClaudeCodeInventory {
    /// Supply the trusted config root explicitly. No HOME or agent environment
    /// variable is read. Symlinks in ancestors of this root are the caller's
    /// responsibility; this is a metadata snapshot, not an access sandbox.
    pub fn new(root: impl Into<PathBuf>) -> Result<Self, InvalidRoot> {
        let root = root.into();
        if !root.is_absolute()
            || root
                .components()
                .any(|part| matches!(part, Component::ParentDir))
        {
            return Err(InvalidRoot);
        }
        // A trailing separator can make metadata follow a directory symlink on
        // some platforms. Inspect the root itself, not `root-link/` or `root/.`.
        let root = root
            .components()
            .filter(|part| !matches!(part, Component::CurDir))
            .collect();
        Ok(Self { root })
    }

    /// Enumerate the fixed allowlist without opening any file contents.
    ///
    /// Only immediate skill directories and immediate agent/command Markdown
    /// files are considered. Hidden names and all other root entries are ignored.
    /// Output is sorted by relative path. I/O failures are explicit diagnostics.
    pub fn scan(&self) -> Inventory {
        let mut inventory = Inventory {
            root_status: RootStatus::Missing,
            items: Vec::new(),
            issues: Vec::new(),
        };
        match self.metadata(Path::new("")) {
            Ok(None) => return inventory,
            Ok(Some(metadata)) if is_link(&metadata) => {
                inventory.root_status = RootStatus::Rejected;
                issue(&mut inventory, Path::new(""), IssueKind::LinkOrReparsePoint);
                return inventory;
            }
            Ok(Some(metadata)) if !metadata.is_dir() => {
                inventory.root_status = RootStatus::Rejected;
                issue(&mut inventory, Path::new(""), IssueKind::UnexpectedFileType);
                return inventory;
            }
            Err(error) => {
                inventory.root_status = RootStatus::Rejected;
                issue(&mut inventory, Path::new(""), IssueKind::Io(error.kind()));
                return inventory;
            }
            Ok(Some(_)) => inventory.root_status = RootStatus::Present,
        }

        self.candidate(
            Path::new("CLAUDE.md"),
            ItemKind::Instructions,
            &mut inventory,
        );
        for (directory, kind) in [
            ("skills", ItemKind::Skill),
            ("agents", ItemKind::Agent),
            ("commands", ItemKind::Command),
        ] {
            self.collection(Path::new(directory), kind, &mut inventory);
        }
        inventory
            .items
            .sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
        inventory
            .issues
            .sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
        inventory
    }

    fn metadata(&self, relative: &Path) -> io::Result<Option<Metadata>> {
        let path = if relative.as_os_str().is_empty() {
            self.root.clone()
        } else {
            self.root.join(relative)
        };
        match fs::symlink_metadata(path) {
            Ok(metadata) => Ok(Some(metadata)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn candidate(&self, path: &Path, kind: ItemKind, inventory: &mut Inventory) {
        match self.metadata(path) {
            Ok(Some(metadata)) if is_link(&metadata) => {
                issue(inventory, path, IssueKind::LinkOrReparsePoint);
            }
            Ok(Some(metadata)) if metadata.is_file() => {
                inventory.items.push(InventoryItem {
                    kind,
                    relative_path: path.to_owned(),
                });
            }
            Ok(Some(_)) => issue(inventory, path, IssueKind::UnexpectedFileType),
            Ok(None) if kind == ItemKind::Skill => {
                issue(inventory, path, IssueKind::MissingSkillManifest)
            }
            Ok(None) => {}
            Err(error) => issue(inventory, path, IssueKind::Io(error.kind())),
        }
    }

    fn collection(&self, directory: &Path, kind: ItemKind, inventory: &mut Inventory) {
        match self.metadata(directory) {
            Ok(None) => return,
            Ok(Some(metadata)) if is_link(&metadata) => {
                issue(inventory, directory, IssueKind::LinkOrReparsePoint);
                return;
            }
            Ok(Some(metadata)) if !metadata.is_dir() => {
                issue(inventory, directory, IssueKind::UnexpectedFileType);
                return;
            }
            Err(error) => {
                issue(inventory, directory, IssueKind::Io(error.kind()));
                return;
            }
            Ok(Some(_)) => {}
        }
        // Buffer names before inspecting children. A failed or over-limit listing
        // must never return an arbitrary partial subset based on read_dir order.
        let entries = match self.entries(directory) {
            Ok(entries) => entries,
            Err(kind) => {
                issue(inventory, directory, kind);
                return;
            }
        };
        for name in entries {
            if name.to_string_lossy().starts_with('.') {
                continue;
            }
            let relative = directory.join(name);
            if kind != ItemKind::Skill {
                if relative
                    .extension()
                    .is_some_and(|extension| extension == "md")
                {
                    self.candidate(&relative, kind, inventory);
                }
                continue;
            }
            match self.metadata(&relative) {
                Ok(Some(metadata)) if is_link(&metadata) => {
                    issue(inventory, &relative, IssueKind::LinkOrReparsePoint);
                }
                Ok(Some(metadata)) if metadata.is_dir() => {
                    self.candidate(&relative.join("SKILL.md"), kind, inventory);
                }
                Ok(Some(_)) => issue(inventory, &relative, IssueKind::UnexpectedFileType),
                Ok(None) => issue(inventory, &relative, IssueKind::Io(io::ErrorKind::NotFound)),
                Err(error) => issue(inventory, &relative, IssueKind::Io(error.kind())),
            }
        }
    }

    fn entries(&self, directory: &Path) -> Result<Vec<std::ffi::OsString>, IssueKind> {
        let entries =
            fs::read_dir(self.root.join(directory)).map_err(|error| IssueKind::Io(error.kind()))?;
        let mut names = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| IssueKind::Io(error.kind()))?;
            if names.len() == MAX_COLLECTION_ENTRIES {
                return Err(IssueKind::CollectionLimitExceeded);
            }
            names.push(entry.file_name());
        }
        names.sort();
        Ok(names)
    }
}

fn issue(inventory: &mut Inventory, path: &Path, kind: IssueKind) {
    inventory.issues.push(InventoryIssue {
        relative_path: path.to_owned(),
        kind,
    });
}

fn is_link(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}
