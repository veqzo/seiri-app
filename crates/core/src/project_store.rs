//! Registered project folders for project profiles (ADR 0027).
//! Reads only Seiri files and folder metadata; never writes into a project folder.
use crate::profile_store::{
    check_directory, is_link, publish, read_profile, replace, unique_directory, ProfileStore,
    StoreError,
};
use crate::{
    file_transactions::{folder_identity, lock_seiri, ProjectScope, TransactionError},
    safe_fs,
};
use serde::{Deserialize, Serialize};
#[cfg(windows)]
use std::path::{Component, Prefix};
use std::{
    fs,
    path::{Path, PathBuf},
};

const MAX_PROJECTS: usize = 512;
const MAX_RECORD_BYTES: usize = 8 * 1024;
const RECORD: &str = "project.json";
const ACTIVE_STATE: &str = "activation-state.json";
const PENDING: &str = "activation-pending.json";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectSummary {
    pub id: String,
    /// Last component of the folder, for display.
    pub name: String,
    pub path: PathBuf,
    /// The folder exists and is a real directory.
    pub available: bool,
}

pub struct ProjectListing {
    pub projects: Vec<ProjectSummary>,
    pub skipped: usize,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u32,
    path: String,
}

pub struct ProjectStore {
    root: PathBuf,
    home: PathBuf,
}

impl ProjectStore {
    /// `root` is the trusted Seiri root, `home` the user's home folder. Neither comes from IPC.
    pub fn new(root: PathBuf, home: PathBuf) -> Self {
        Self { root, home }
    }

    /// `folder` comes from the native folder dialog, never from IPC.
    pub fn register(&self, folder: &Path) -> Result<ProjectSummary, StoreError> {
        let projects = self.projects_directory(true)?;
        // Under the lock, two registrations of one folder cannot both pass the duplicate check.
        let _lock = self.lock()?;
        if fs::read_dir(&projects).map_err(io)?.count() >= MAX_PROJECTS {
            return Err(StoreError::Limit);
        }
        let path = self.checked_folder(folder, None)?;
        let id = new_id()?;
        let directory = projects.join(&id);
        fs::create_dir(&directory).map_err(io)?;
        let record = Record {
            version: 1,
            path: path_text(&path)?,
        };
        let bytes = serde_json::to_vec_pretty(&record).map_err(|_| StoreError::Io)?;
        if let Err(error) = publish(&directory.join(RECORD), &bytes) {
            // The folder is new and empty apart from a failed temporary file.
            let _ = fs::remove_dir_all(&directory);
            return Err(error);
        }
        Ok(summary(id, path))
    }

    pub fn list(&self) -> Result<ProjectListing, StoreError> {
        let mut listing = ProjectListing {
            projects: Vec::new(),
            skipped: 0,
        };
        let directory = match self.projects_directory(false) {
            Ok(path) => path,
            Err(StoreError::NotFound) => return Ok(listing),
            Err(error) => return Err(error),
        };
        for (index, entry) in fs::read_dir(directory).map_err(io)?.enumerate() {
            if index >= MAX_PROJECTS {
                return Err(StoreError::Limit);
            }
            let entry = entry.map_err(io)?;
            let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
                listing.skipped += 1;
                continue;
            };
            match self.load(&id) {
                Ok(path) => listing.projects.push(summary(id, path)),
                Err(StoreError::Io) => return Err(StoreError::Io),
                Err(_) => listing.skipped += 1,
            }
        }
        listing
            .projects
            .sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
        Ok(listing)
    }

    /// Profile store of a registered project.
    pub fn profiles(&self, id: &str) -> Result<ProfileStore, StoreError> {
        self.load(id)?;
        Ok(ProfileStore::project(self.root.clone(), id))
    }

    /// Points a project without an active profile to a moved folder.
    pub fn relink(&self, id: &str, folder: &Path) -> Result<ProjectSummary, StoreError> {
        let _lock = self.lock()?;
        self.load(id)?;
        let directory = self.project_directory(id)?;
        self.ensure_inactive(&directory)?;
        let path = self.checked_folder(folder, Some(id))?;
        let record_path = directory.join(RECORD);
        let original = read_record_text(&record_path)?;
        let backup = self.backup_directory(id)?;
        publish(&backup.join(RECORD), original.as_bytes())?;
        let record = Record {
            version: 1,
            path: path_text(&path)?,
        };
        let bytes = serde_json::to_vec_pretty(&record).map_err(|_| StoreError::Io)?;
        if read_record_text(&record_path)? != original {
            return Err(StoreError::Conflict);
        }
        replace(&record_path, &bytes)?;
        Ok(summary(id.to_owned(), path))
    }

    /// Moves the project's Seiri folder into a backup. Deletes nothing.
    pub fn unregister(&self, id: &str) -> Result<(), StoreError> {
        validate_id(id)?;
        let _lock = self.lock()?;
        let directory = self.project_directory(id)?;
        self.ensure_inactive(&directory)?;
        let backup = self.backup_directory(id)?;
        fs::remove_dir(&backup).map_err(io)?;
        fs::rename(&directory, &backup).map_err(io)
    }

    /// The activation target of a registered project. Takes no lock: activation calls it
    /// again under the transaction lock. Fails when the folder moved, became a link or
    /// protected, or when another readable registration names the same folder.
    pub(crate) fn activation_scope(&self, id: &str) -> Result<ProjectScope, StoreError> {
        let path = self.load(id)?;
        if self.checked_folder(&path, Some(id))? != path {
            return Err(StoreError::Conflict);
        }
        let root = safe_fs::open_root(&path).map_err(|_| StoreError::UnsafePath)?;
        Ok(ProjectScope {
            id: id.to_owned(),
            path,
            identity: folder_identity(&root).map_err(io)?,
        })
    }

    /// IDs of the projects that hold an `activation-state.json` (a plain file, links are
    /// not followed); the release of MCP ownership visits each of them. Entries with an
    /// invalid name are skipped; a listing error is an error.
    pub(crate) fn ids_with_state(&self) -> Result<Vec<String>, StoreError> {
        let directory = match self.projects_directory(false) {
            Ok(path) => path,
            Err(StoreError::NotFound) => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut ids = Vec::new();
        for (index, entry) in fs::read_dir(directory).map_err(io)?.enumerate() {
            if index >= MAX_PROJECTS {
                return Err(StoreError::Limit);
            }
            let entry = entry.map_err(io)?;
            let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if validate_id(&id).is_ok()
                && fs::symlink_metadata(entry.path().join(ACTIVE_STATE))
                    .is_ok_and(|meta| meta.is_file())
            {
                ids.push(id);
            }
        }
        ids.sort();
        Ok(ids)
    }

    /// Activation writes `activation-state.json` under this lock, so the inactive check holds.
    fn lock(&self) -> Result<fs::File, StoreError> {
        check_directory(&self.root, false)?;
        let seiri = safe_fs::open_root(&self.root).map_err(io)?;
        lock_seiri(&seiri).map_err(|error| match error {
            TransactionError::RecoveryRequired => StoreError::Busy,
            TransactionError::Invalid => StoreError::UnsafePath,
            _ => StoreError::Io,
        })
    }

    fn load(&self, id: &str) -> Result<PathBuf, StoreError> {
        validate_id(id)?;
        let directory = self.project_directory(id)?;
        let text = read_record_text(&directory.join(RECORD))?;
        let record: Record = serde_json::from_str(&text).map_err(|_| StoreError::InvalidProfile)?;
        if record.version != 1 {
            return Err(StoreError::InvalidProfile);
        }
        let path = PathBuf::from(record.path);
        if !path.is_absolute() || canonical_text(&path).is_none() {
            return Err(StoreError::InvalidProfile);
        }
        Ok(path)
    }

    fn projects_directory(&self, create: bool) -> Result<PathBuf, StoreError> {
        check_directory(&self.root, create)?;
        let path = self.root.join("projects");
        check_directory(&path, create)?;
        Ok(path)
    }

    fn project_directory(&self, id: &str) -> Result<PathBuf, StoreError> {
        let path = self.projects_directory(false)?.join(id);
        check_directory(&path, false)?;
        Ok(path)
    }

    /// Returns an empty `backups/<timestamp>/projects/<id>/` folder.
    fn backup_directory(&self, id: &str) -> Result<PathBuf, StoreError> {
        check_directory(&self.root, false)?;
        let backups = self.root.join("backups");
        check_directory(&backups, true)?;
        let mut path = unique_directory(&backups)?;
        for part in ["projects", id] {
            path.push(part);
            fs::create_dir(&path).map_err(io)?;
        }
        Ok(path)
    }

    /// No project state and no pending transaction of any scope.
    fn ensure_inactive(&self, directory: &Path) -> Result<(), StoreError> {
        for (path, error) in [
            (directory.join(ACTIVE_STATE), StoreError::ProjectActive),
            (self.root.join(PENDING), StoreError::Busy),
        ] {
            match fs::symlink_metadata(path) {
                Ok(_) => return Err(error),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(io(error)),
            }
        }
        Ok(())
    }

    /// Canonical, unprotected, not yet registered folder. `own` skips that registration.
    fn checked_folder(&self, folder: &Path, own: Option<&str>) -> Result<PathBuf, StoreError> {
        if !folder.is_absolute() {
            return Err(StoreError::UnsafePath);
        }
        let metadata = fs::symlink_metadata(folder).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                StoreError::NotFound
            } else {
                io(error)
            }
        })?;
        if is_link(&metadata) || !metadata.is_dir() {
            return Err(StoreError::UnsafePath);
        }
        let path = canonical(folder)?;
        check_directory(&path, false)?;
        let key = canonical_text(&path).ok_or(StoreError::UnsafePath)?;

        let home = canonical(&self.home).unwrap_or_else(|_| self.home.clone());
        let claude = canonical(&home.join(".claude")).unwrap_or_else(|_| home.join(".claude"));
        let seiri = canonical(&self.root).unwrap_or_else(|_| self.root.clone());
        let protected = |candidate: &Path| {
            same(candidate, &home) || inside(candidate, &claude) || inside(candidate, &seiri)
        };
        // A `.claude` link inside the project must not lead to the home, Claude or Seiri folders.
        let claude_link = canonical(&path.join(".claude")).ok();
        if protected(&path) || claude_link.is_some_and(|target| protected(&target)) {
            return Err(StoreError::ProtectedFolder);
        }

        let identity = file_identity(&path);
        for project in self.list()?.projects {
            if Some(project.id.as_str()) == own {
                continue;
            }
            let duplicate = canonical_text(&project.path).as_deref() == Some(key.as_str())
                || (identity.is_some() && identity == file_identity(&project.path));
            if duplicate {
                return Err(StoreError::ProjectRegistered);
            }
        }
        Ok(path)
    }
}

fn io(_: std::io::Error) -> StoreError {
    StoreError::Io
}

fn summary(id: String, path: PathBuf) -> ProjectSummary {
    let available = fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_dir() && !is_link(&meta));
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_owned();
    ProjectSummary {
        id,
        name,
        path,
        available,
    }
}

fn read_record_text(path: &Path) -> Result<String, StoreError> {
    let text = read_profile(path)?;
    if text.len() > MAX_RECORD_BYTES {
        return Err(StoreError::Limit);
    }
    Ok(text)
}

fn new_id() -> Result<String, StoreError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| StoreError::Io)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn validate_id(id: &str) -> Result<(), StoreError> {
    if id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        Ok(())
    } else {
        Err(StoreError::NotFound)
    }
}

fn path_text(path: &Path) -> Result<String, StoreError> {
    path.to_str()
        .map(str::to_owned)
        .ok_or(StoreError::UnsafePath)
}

/// Resolves links in the path. On Windows, strips the verbatim prefix and rejects non-drive paths.
fn canonical(path: &Path) -> Result<PathBuf, StoreError> {
    let resolved = fs::canonicalize(path).map_err(io)?;
    #[cfg(windows)]
    {
        let text = resolved.to_str().ok_or(StoreError::UnsafePath)?;
        let plain = text.strip_prefix(r"\\?\").unwrap_or(text);
        let path = PathBuf::from(plain);
        match path.components().next() {
            // Win32 drops trailing dots and spaces that a verbatim path keeps; the plain
            // form must name the same folder.
            Some(Component::Prefix(prefix))
                if matches!(prefix.kind(), Prefix::Disk(_))
                    && fs::canonicalize(&path).ok().as_deref() == Some(resolved.as_path()) =>
            {
                Ok(path)
            }
            _ => Err(StoreError::UnsafePath),
        }
    }
    #[cfg(not(windows))]
    Ok(resolved)
}

/// Comparison key: case-insensitive on Windows and macOS.
fn canonical_text(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    #[cfg(windows)]
    {
        if !matches!(
            path.components().next(),
            Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_))
        ) {
            return None;
        }
        Some(
            text.replace('/', "\\")
                .trim_end_matches('\\')
                .to_lowercase(),
        )
    }
    #[cfg(target_os = "macos")]
    {
        Some(text.trim_end_matches('/').to_lowercase())
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        Some(text.trim_end_matches('/').to_owned())
    }
}

fn same(a: &Path, b: &Path) -> bool {
    canonical_text(a).is_some() && canonical_text(a) == canonical_text(b)
}

/// `path` equals `parent` or lies below it.
fn inside(path: &Path, parent: &Path) -> bool {
    path.ancestors().any(|ancestor| same(ancestor, parent))
}

/// Device and inode on Unix, volume serial and file index on Windows, read from an open handle.
fn file_identity(path: &Path) -> Option<(u64, u64)> {
    folder_identity(&safe_fs::open_root(path).ok()?).ok()
}

#[cfg(test)]
mod tests {
    use super::file_identity;

    #[test]
    fn file_identity_names_the_folder_not_the_spelling() {
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("seiri-identity-{}", std::process::id()));
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::create_dir_all(root.join("b")).unwrap();
        let a = file_identity(&root.join("a"));
        assert!(a.is_some());
        assert_eq!(a, file_identity(&root.join("a")));
        assert_ne!(a, file_identity(&root.join("b")));
        assert_eq!(file_identity(&root.join("missing")), None);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
