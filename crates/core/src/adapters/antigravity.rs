//! Read-only metadata inventory of Antigravity's documented global paths.
//! A native caller supplies the config root and search path. No contents are read
//! and the CLI is never launched. A candidate is not proof that agy loads it.

use super::{Detection, Inventory, InventoryIssue, InventoryItem, IssueKind, ItemKind, RootStatus};
use crate::{profiles::AgentId, safe_fs};
use cap_fs_ext::DirExt;
use cap_std::fs::{Dir, Metadata};
use std::{
    env,
    ffi::OsStr,
    io,
    path::{Component, Path, PathBuf},
};

/// A collection that exceeds this limit is omitted rather than partially listed.
pub const MAX_COLLECTION_ENTRIES: usize = 2048;

/// Invalid root input; no filesystem operation has been attempted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidRoot;

impl std::fmt::Display for InvalidRoot {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Expected an absolute configuration root without parent traversal")
    }
}
impl std::error::Error for InvalidRoot {}

pub struct AntigravityInventory {
    root: PathBuf,
}

impl AntigravityInventory {
    /// `root` is the trusted absolute config root, normally `~/.gemini/config`.
    /// No environment variables or home directory are consulted.
    pub fn new(root: impl Into<PathBuf>) -> Result<Self, InvalidRoot> {
        let root = root.into();
        if !root.is_absolute()
            || root.components().any(|part| match part {
                Component::ParentDir => true,
                // Verbatim `\?\` paths report `..` as a normal component.
                Component::Normal(name) => name == "..",
                _ => false,
            })
        {
            return Err(InvalidRoot);
        }
        let root = root
            .components()
            .filter(|part| !matches!(part, Component::CurDir))
            .collect();
        Ok(Self { root })
    }

    /// Locate the binary by name on an explicitly supplied PATH. Never executes it.
    pub fn detect(&self, search_path: Option<&OsStr>) -> Detection {
        Detection {
            agent: AgentId::Antigravity,
            binary: search_path.and_then(find_binary),
            config_root: self.scan().root_status,
        }
    }

    /// List only AGENTS.md and one-level skills, without opening file contents.
    pub fn scan(&self) -> Inventory {
        let mut inventory = Inventory {
            root_status: RootStatus::Missing,
            items: Vec::new(),
            issues: Vec::new(),
        };
        let root = match safe_fs::open_root(&self.root) {
            Ok(root) => root,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return inventory,
            Err(error) => {
                inventory.root_status = RootStatus::Rejected;
                issue(&mut inventory, Path::new(""), IssueKind::Io(error.kind()));
                return inventory;
            }
        };
        inventory.root_status = RootStatus::Present;
        candidate(
            &root,
            "AGENTS.md",
            Path::new("AGENTS.md"),
            ItemKind::Instructions,
            &mut inventory,
        );
        self.skills(&root, &mut inventory);
        inventory
            .items
            .sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
        inventory
            .issues
            .sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
        inventory
    }

    fn skills(&self, root: &Dir, inventory: &mut Inventory) {
        let path = Path::new("skills");
        let metadata = match root.symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return,
            Err(error) => {
                issue(inventory, path, IssueKind::Io(error.kind()));
                return;
            }
        };
        if is_link(&metadata) {
            issue(inventory, path, IssueKind::LinkOrReparsePoint);
            return;
        }
        if !metadata.is_dir() {
            issue(inventory, path, IssueKind::UnexpectedFileType);
            return;
        }
        let dir = match root
            .open_dir_nofollow(path)
            .and_then(safe_fs::checked_directory)
        {
            Ok(dir) => dir,
            Err(error) => {
                issue(inventory, path, IssueKind::Io(error.kind()));
                return;
            }
        };
        let names = match entries(&dir) {
            Ok(names) => names,
            Err(kind) => {
                issue(inventory, path, kind);
                return;
            }
        };
        for name in names {
            if name.to_string_lossy().starts_with('.') {
                continue;
            }
            let relative = path.join(&name);
            match dir.symlink_metadata(&name) {
                Ok(metadata) if is_link(&metadata) => {
                    issue(inventory, &relative, IssueKind::LinkOrReparsePoint)
                }
                Ok(metadata) if metadata.is_dir() => {
                    match dir
                        .open_dir_nofollow(&name)
                        .and_then(safe_fs::checked_directory)
                    {
                        Ok(skill) => candidate(
                            &skill,
                            "SKILL.md",
                            &relative.join("SKILL.md"),
                            ItemKind::Skill,
                            inventory,
                        ),
                        Err(error) => issue(inventory, &relative, IssueKind::Io(error.kind())),
                    }
                }
                Ok(metadata) if metadata.is_file() => {
                    issue(inventory, &relative, IssueKind::LooseSkillFile)
                }
                Ok(_) => issue(inventory, &relative, IssueKind::UnexpectedFileType),
                Err(error) => issue(inventory, &relative, IssueKind::Io(error.kind())),
            }
        }
    }
}

fn entries(dir: &Dir) -> Result<Vec<std::ffi::OsString>, IssueKind> {
    let mut names = Vec::new();
    for entry in dir.entries().map_err(|error| IssueKind::Io(error.kind()))? {
        let entry = entry.map_err(|error| IssueKind::Io(error.kind()))?;
        if names.len() == MAX_COLLECTION_ENTRIES {
            return Err(IssueKind::CollectionLimitExceeded);
        }
        names.push(entry.file_name());
    }
    names.sort();
    Ok(names)
}

fn candidate(dir: &Dir, name: &str, path: &Path, kind: ItemKind, inventory: &mut Inventory) {
    match dir.symlink_metadata(name) {
        Ok(metadata) if is_link(&metadata) => issue(inventory, path, IssueKind::LinkOrReparsePoint),
        Ok(metadata) if metadata.is_file() => inventory.items.push(InventoryItem {
            kind,
            relative_path: path.to_owned(),
        }),
        Ok(_) => issue(inventory, path, IssueKind::UnexpectedFileType),
        Err(error) if error.kind() == io::ErrorKind::NotFound && kind == ItemKind::Skill => {
            issue(inventory, path, IssueKind::MissingSkillManifest)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => issue(inventory, path, IssueKind::Io(error.kind())),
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
        use cap_std::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn find_binary(search_path: &OsStr) -> Option<PathBuf> {
    #[cfg(windows)]
    const BINARY: &str = "agy.exe";
    #[cfg(not(windows))]
    const BINARY: &str = "agy";
    env::split_paths(search_path)
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join(BINARY))
        .find(|path| std::fs::metadata(path).is_ok_and(|metadata| metadata.is_file()))
}
