//! Local library import. Only named Markdown descriptors and complete skill bundles.
use crate::{
    profile_store::{check_directory, publish, unique_id, validate_name},
    safe_fs,
};
use cap_std::fs::Dir;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

const MAX_ITEMS: usize = 512;
const MAX_MARKDOWN: usize = 256 * 1024;
const MAX_SUPPORT: usize = 1024 * 1024;
const MAX_OPERATION: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Kind {
    Mcp,
    Skill,
    Agent,
    Command,
    Instructions,
}
impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mcp => "mcp",
            Self::Skill => "skill",
            Self::Agent => "agent",
            Self::Command => "command",
            Self::Instructions => "instructions",
        }
    }
    pub fn parse(value: &str) -> Result<Self, LibraryError> {
        match value {
            "mcp" => Ok(Self::Mcp),
            "skill" => Ok(Self::Skill),
            "agent" => Ok(Self::Agent),
            "command" => Ok(Self::Command),
            "instructions" => Ok(Self::Instructions),
            _ => Err(LibraryError::Invalid),
        }
    }
    fn folder(self) -> &'static str {
        match self {
            Self::Mcp => "mcp",
            Self::Skill => "skills",
            Self::Agent => "agents",
            Self::Command => "commands",
            Self::Instructions => "instructions",
        }
    }
    fn descriptor(self, name: &str) -> PathBuf {
        if self == Self::Skill {
            Path::new("skills").join(name).join("SKILL.md")
        } else if self == Self::Mcp {
            Path::new("mcp").join(format!("{name}.json"))
        } else {
            Path::new(self.folder()).join(format!("{name}.md"))
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LibraryError {
    Invalid,
    Missing,
    Unavailable,
    Limit,
}
impl std::fmt::Display for LibraryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Invalid => "The library item is invalid or uses an unsafe path. Reload the library.",
            Self::Missing => "The library item no longer exists. Reload the library.",
            Self::Unavailable => "The library is unavailable. Check folder permissions, then retry.",
            Self::Limit => "The library operation exceeded its size or entry limit. Reduce the source collection and retry.",
        })
    }
}
impl std::error::Error for LibraryError {}
fn io(error: io::Error) -> LibraryError {
    match error.kind() {
        io::ErrorKind::NotFound => LibraryError::Missing,
        io::ErrorKind::InvalidInput => LibraryError::Invalid,
        io::ErrorKind::FileTooLarge => LibraryError::Limit,
        _ => LibraryError::Unavailable,
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LibraryItem {
    pub kind: Kind,
    pub name: String,
    pub bytes: usize,
}
pub struct LibraryListing {
    pub items: Vec<LibraryItem>,
    pub rejected: usize,
}
#[derive(Default, Debug)]
pub struct ImportReport {
    pub imported: usize,
    pub conflicts: usize,
    pub rejected: usize,
    pub failed: usize,
    pub source_missing: bool,
}

pub struct LibraryStore {
    root: PathBuf,
}
struct Candidate {
    kind: Kind,
    name: String,
    source: PathBuf,
}
pub(crate) type StagedEntry = (PathBuf, Option<Vec<u8>>);

struct Bundle {
    kind: Kind,
    name: String,
    files: Vec<StagedEntry>,
}

impl LibraryStore {
    pub fn new(seiri_root: PathBuf) -> Self {
        Self { root: seiri_root }
    }

    pub fn list(&self) -> Result<LibraryListing, LibraryError> {
        let root = match safe_fs::open_root(&self.root.join("library")) {
            Ok(root) => root,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(LibraryListing {
                    items: vec![],
                    rejected: 0,
                })
            }
            Err(error) => return Err(io(error)),
        };
        let (candidates, mut rejected) = candidates(&root, false)?;
        let mut items = Vec::new();
        let mut budget = 0;
        for candidate in candidates {
            if candidate.kind == Kind::Mcp {
                match self.mcp().summary(&candidate.name) {
                    Ok(summary) => {
                        budget += summary.bytes;
                        if budget > MAX_OPERATION {
                            return Err(LibraryError::Limit);
                        }
                        items.push(LibraryItem {
                            kind: Kind::Mcp,
                            name: candidate.name,
                            bytes: summary.bytes,
                        });
                    }
                    Err(_) => rejected += 1,
                }
                continue;
            }
            match read_markdown(&root, &candidate.source, &mut budget) {
                Ok(text) => items.push(LibraryItem {
                    kind: candidate.kind,
                    name: candidate.name,
                    bytes: text.len(),
                }),
                Err(LibraryError::Limit) if budget > MAX_OPERATION => {
                    return Err(LibraryError::Limit)
                }
                Err(_) => rejected += 1,
            }
        }
        Ok(LibraryListing { items, rejected })
    }

    pub fn preview(&self, kind: Kind, name: &str) -> Result<String, LibraryError> {
        valid_name(name)?;
        if kind == Kind::Mcp {
            return self.mcp().preview(name).map_err(|_| LibraryError::Invalid);
        }
        let root = safe_fs::open_root(&self.root.join("library")).map_err(io)?;
        read_markdown(&root, &kind.descriptor(name), &mut 0)
    }

    pub fn contains(&self, kind: Kind, name: &str) -> bool {
        self.preview(kind, name).is_ok()
    }

    pub fn mcp(&self) -> crate::mcp::McpLibrary {
        crate::mcp::McpLibrary::new(self.root.clone())
    }

    pub fn import_claude(&self, source: &Path) -> Result<ImportReport, LibraryError> {
        let root = match safe_fs::open_root(source) {
            Ok(root) => root,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(ImportReport {
                    source_missing: true,
                    ..Default::default()
                })
            }
            Err(error) => return Err(io(error)),
        };
        let (candidates, rejected) = candidates(&root, true)?;
        let mut report = ImportReport {
            rejected,
            ..Default::default()
        };
        let mut bundles = Vec::new();
        let mut budget = 0;
        // Read and validate the bounded operation before the first destination write.
        for candidate in candidates {
            valid_name(&candidate.name)?;
            let descriptor = read_markdown(&root, &candidate.source, &mut budget);
            let files = if candidate.kind == Kind::Skill {
                descriptor.and_then(|_| {
                    let dir = safe_fs::open_dir(
                        &root,
                        candidate.source.parent().ok_or(LibraryError::Invalid)?,
                    )
                    .map_err(io)?;
                    let mut files = Vec::new();
                    collect_skill(&dir, Path::new(""), 0, &mut 0, &mut budget, &mut files)?;
                    if files
                        .iter()
                        .filter_map(|(_, bytes)| bytes.as_ref())
                        .map(Vec::len)
                        .sum::<usize>()
                        > 8 * MAX_SUPPORT
                    {
                        return Err(LibraryError::Limit);
                    }
                    let descriptor = files
                        .iter()
                        .find(|(path, _)| path == Path::new("SKILL.md"))
                        .and_then(|(_, bytes)| bytes.as_ref())
                        .ok_or(LibraryError::Invalid)?;
                    std::str::from_utf8(descriptor).map_err(|_| LibraryError::Invalid)?;
                    Ok(files)
                })
            } else {
                descriptor.map(|text| vec![(PathBuf::new(), Some(text.into_bytes()))])
            };
            if budget > MAX_OPERATION {
                return Err(LibraryError::Limit);
            }
            match files {
                Ok(files) => bundles.push(Bundle {
                    kind: candidate.kind,
                    name: candidate.name,
                    files,
                }),
                Err(_) => report.rejected += 1,
            }
        }
        if bundles.is_empty() {
            return Ok(report);
        }
        check_directory(&self.root, true).map_err(|_| LibraryError::Unavailable)?;
        let library = self.root.join("library");
        check_directory(&library, true).map_err(|_| LibraryError::Unavailable)?;
        for bundle in bundles {
            let folder = library.join(bundle.kind.folder());
            if check_directory(&folder, true).is_err() {
                report.failed += 1;
                continue;
            }
            let destination = if bundle.kind == Kind::Skill {
                folder.join(&bundle.name)
            } else {
                folder.join(format!("{}.md", bundle.name))
            };
            match fs::symlink_metadata(&destination) {
                Ok(_) => {
                    report.conflicts += 1;
                    continue;
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                Err(_) => {
                    report.failed += 1;
                    continue;
                }
            }
            let result = if bundle.kind == Kind::Skill {
                publish_skill(&folder, &destination, &bundle.files)
            } else {
                publish(
                    &destination,
                    bundle.files[0].1.as_ref().ok_or(LibraryError::Invalid)?,
                )
                .map_err(|_| LibraryError::Unavailable)
            };
            match result {
                Ok(()) => report.imported += 1,
                Err(_) => report.failed += 1,
            }
        }
        Ok(report)
    }
}

fn valid_name(name: &str) -> Result<(), LibraryError> {
    validate_name(name).map_err(|_| LibraryError::Invalid)
}

fn candidates(root: &Dir, source: bool) -> Result<(Vec<Candidate>, usize), LibraryError> {
    let mut result = Vec::new();
    let mut rejected = 0;
    if source && root.symlink_metadata("CLAUDE.md").is_ok() {
        result.push(Candidate {
            kind: Kind::Instructions,
            name: "claude-global".into(),
            source: "CLAUDE.md".into(),
        });
    }
    for kind in [
        Kind::Mcp,
        Kind::Skill,
        Kind::Agent,
        Kind::Command,
        Kind::Instructions,
    ] {
        if source && matches!(kind, Kind::Instructions | Kind::Mcp) {
            continue;
        }
        let dir = match safe_fs::open_dir(root, Path::new(kind.folder())) {
            Ok(dir) => dir,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => {
                rejected += 1;
                continue;
            }
        };
        for entry in entries(&dir, MAX_ITEMS)? {
            let Some(name) = entry.to_str() else {
                rejected += 1;
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            let identifier = if kind == Kind::Skill {
                name
            } else {
                let Some(stem) = name.strip_suffix(if kind == Kind::Mcp { ".json" } else { ".md" })
                else {
                    continue;
                };
                stem
            };
            if valid_name(identifier).is_err() {
                rejected += 1;
                continue;
            }
            result.push(Candidate {
                kind,
                name: identifier.into(),
                source: kind.descriptor(identifier),
            });
            if result.len() > MAX_ITEMS {
                return Err(LibraryError::Limit);
            }
        }
    }
    result.sort_by(|a, b| (a.kind, &a.name).cmp(&(b.kind, &b.name)));
    Ok((result, rejected))
}

fn entries(dir: &Dir, max: usize) -> Result<Vec<std::ffi::OsString>, LibraryError> {
    let mut names = Vec::new();
    for entry in dir.entries().map_err(io)? {
        if names.len() >= max {
            return Err(LibraryError::Limit);
        }
        names.push(entry.map_err(io)?.file_name());
    }
    names.sort();
    Ok(names)
}

fn read_bytes(
    dir: &Dir,
    path: &Path,
    limit: usize,
    budget: &mut usize,
) -> Result<Vec<u8>, LibraryError> {
    let bytes = safe_fs::read(dir, path, limit).map_err(io)?;
    *budget += bytes.len();
    if *budget > MAX_OPERATION {
        return Err(LibraryError::Limit);
    }
    Ok(bytes)
}
fn read_markdown(dir: &Dir, path: &Path, budget: &mut usize) -> Result<String, LibraryError> {
    String::from_utf8(read_bytes(dir, path, MAX_MARKDOWN, budget)?)
        .map_err(|_| LibraryError::Invalid)
}

fn permitted_support_name(name: &str) -> bool {
    safe_fs::permitted_component(name)
}

pub(crate) fn collect_skill(
    dir: &Dir,
    relative: &Path,
    depth: usize,
    count: &mut usize,
    budget: &mut usize,
    files: &mut Vec<StagedEntry>,
) -> Result<(), LibraryError> {
    if depth > 8 {
        return Err(LibraryError::Limit);
    }
    for name in entries(dir, 256)? {
        *count += 1;
        if *count > 256 {
            return Err(LibraryError::Limit);
        }
        let text = name.to_str().ok_or(LibraryError::Invalid)?;
        if !permitted_support_name(text) {
            return Err(LibraryError::Invalid);
        }
        let meta = dir.symlink_metadata(&name).map_err(io)?;
        if meta.is_symlink() {
            return Err(LibraryError::Invalid);
        }
        if meta.is_dir() {
            let child = safe_fs::open_dir(dir, Path::new(&name)).map_err(io)?;
            files.push((relative.join(&name), None));
            collect_skill(
                &child,
                &relative.join(&name),
                depth + 1,
                count,
                budget,
                files,
            )?;
        } else {
            let bytes = read_bytes(
                dir,
                Path::new(&name),
                if text == "SKILL.md" {
                    MAX_MARKDOWN
                } else {
                    MAX_SUPPORT
                },
                budget,
            )?;
            files.push((relative.join(&name), Some(bytes)));
            if files
                .iter()
                .filter_map(|(_, bytes)| bytes.as_ref())
                .map(Vec::len)
                .sum::<usize>()
                > 8 * MAX_SUPPORT
            {
                return Err(LibraryError::Limit);
            }
        }
    }
    Ok(())
}

fn publish_skill(
    parent: &Path,
    destination: &Path,
    files: &[StagedEntry],
) -> Result<(), LibraryError> {
    let staging = parent.join(format!(".import-{}", unique_id()));
    fs::create_dir(&staging).map_err(io)?;
    let result = (|| {
        for (relative, bytes) in files {
            let path = staging.join(relative);
            let Some(bytes) = bytes else {
                fs::create_dir_all(&path).map_err(io)?;
                continue;
            };
            fs::create_dir_all(path.parent().ok_or(LibraryError::Invalid)?).map_err(io)?;
            publish(&path, bytes).map_err(|_| LibraryError::Unavailable)?;
        }
        fs::rename(&staging, destination).map_err(io)
    })();
    // Only this uniquely created staging directory is removed, never source/destination.
    let _ = fs::remove_dir_all(staging);
    result
}
