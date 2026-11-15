//! Local global and project profiles. No agent paths, secrets or activation.
use crate::library::{Kind, LibraryStore};
use crate::profiles::{
    AgentId, ProfileDocument, ProfileReferences, ProfileSummary, Scope, MAX_PROFILE_BYTES,
};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StoreError {
    InvalidName,
    Exists,
    NotFound,
    InvalidProfile,
    UnsafePath,
    Limit,
    Io,
    RecoveryRequired,
    Conflict,
    ProtectedFolder,
    ProjectRegistered,
    ProjectActive,
    Busy,
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::InvalidName => "Use 1–64 lowercase letters, digits, dots, hyphens or underscores. Start with a letter or digit; avoid device names and trailing dots.",
            Self::Exists => "A profile with this name already exists. Choose another name.",
            Self::NotFound => "The profile no longer exists. Reload the profiles.",
            Self::InvalidProfile => "The profile file is invalid. Check the file before trying again.",
            Self::UnsafePath => "A profile path is a link or is not a regular file or directory. Check the local profile folder.",
            Self::Limit => "The profile storage limit was exceeded. Check the local profile folder.",
            Self::Io => "Profile storage is unavailable. Check folder permissions and free disk space, then retry.",
            Self::RecoveryRequired => "The rename could not be rolled back. Check both profile names and the local backup before retrying.",
            Self::Conflict => "The profile changed on disk. Cancel and reopen the editor before saving.",
            Self::ProtectedFolder => "This folder cannot be a project. Choose a project folder outside the home, Claude and Seiri folders.",
            Self::ProjectRegistered => "This folder is already a registered project.",
            Self::ProjectActive => "A project profile is active in this project. Deactivate it first.",
            Self::Busy => "Another activation is running. Retry when it has finished.",
        })
    }
}
impl std::error::Error for StoreError {}
fn io(_: std::io::Error) -> StoreError {
    StoreError::Io
}

pub struct ProfileListing {
    pub profiles: Vec<ProfileSummary>,
    pub skipped: usize,
}

pub struct ProfileStore {
    root: PathBuf,
    /// Folder of the profile files below `root`; `None` for global profiles.
    project: Option<String>,
}

impl ProfileStore {
    /// Caller supplies a trusted Seiri root, not an IPC path.
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            project: None,
        }
    }

    /// Profiles of one registered project. The caller checks the registration.
    pub(crate) fn project(root: PathBuf, id: &str) -> Self {
        Self {
            root,
            project: Some(id.to_owned()),
        }
    }

    fn scope(&self) -> Scope {
        if self.project.is_some() {
            Scope::Project
        } else {
            Scope::Global
        }
    }

    pub fn library(&self) -> LibraryStore {
        LibraryStore::new(self.root.clone())
    }

    pub fn save_references(
        &self,
        name: &str,
        expected: &ProfileReferences,
        references: &ProfileReferences,
    ) -> Result<ProfileSummary, StoreError> {
        self.save_edit(name, expected, references, None)
    }

    pub fn save_edit(
        &self,
        name: &str,
        expected: &ProfileReferences,
        references: &ProfileReferences,
        targets: Option<(&[AgentId], &[AgentId])>,
    ) -> Result<ProfileSummary, StoreError> {
        let mut document = self.load(name)?;
        if &document.summary().references() != expected
            || targets.is_some_and(|(old, _)| document.summary().targets != old)
        {
            return Err(StoreError::Conflict);
        }
        let original = document.to_toml();
        if let Some((_, updated)) = targets {
            if self.scope() == Scope::Project && updated != [AgentId::Claude] {
                return Err(StoreError::InvalidProfile);
            }
            document
                .set_targets(updated)
                .map_err(|_| StoreError::InvalidProfile)?;
        }
        document
            .set_references(references)
            .map_err(|_| StoreError::InvalidProfile)?;
        let library = self.library();
        for (kind, names, previous) in [
            (Kind::Mcp, &references.mcp, &expected.mcp),
            (Kind::Skill, &references.skills, &expected.skills),
            (Kind::Agent, &references.agents, &expected.agents),
            (Kind::Command, &references.commands, &expected.commands),
        ] {
            for reference in names {
                if !previous.contains(reference) && !library.contains(kind, reference) {
                    return Err(StoreError::InvalidProfile);
                }
            }
        }
        if let Some(instructions) = &references.instructions {
            if expected.instructions.as_ref() != Some(instructions)
                && !library.contains(Kind::Instructions, instructions)
            {
                return Err(StoreError::InvalidProfile);
            }
        }
        if original == document.to_toml() {
            return Ok(document.summary().clone());
        }
        let backups = self.directory("backups", true)?;
        let backup = self.backup_directory(&unique_directory(&backups)?)?;
        publish(&backup.join(format!("{name}.toml")), original.as_bytes())?;
        let path = self.profile_path(name, false)?;
        if read_profile(&path)? != original {
            return Err(StoreError::Conflict);
        }
        replace(&path, document.to_toml().as_bytes())?;
        Ok(document.summary().clone())
    }

    fn directory(&self, name: &str, create: bool) -> Result<PathBuf, StoreError> {
        check_directory(&self.root, create)?;
        let path = self.root.join(name);
        check_directory(&path, create)?;
        Ok(path)
    }

    /// `<backup>/profiles/` or `<backup>/projects/<id>/profiles/`.
    fn backup_directory(&self, backup: &Path) -> Result<PathBuf, StoreError> {
        let mut path = backup.to_path_buf();
        if let Some(id) = &self.project {
            for part in ["projects", id.as_str()] {
                path.push(part);
                fs::create_dir(&path).map_err(io)?;
            }
        }
        path.push("profiles");
        fs::create_dir(&path).map_err(io)?;
        Ok(path)
    }

    fn profiles_directory(&self, create: bool) -> Result<PathBuf, StoreError> {
        let Some(id) = &self.project else {
            return self.directory("profiles", create);
        };
        // The project folder must exist; only its `profiles` folder is created.
        let project = self.directory("projects", false)?.join(id);
        check_directory(&project, false)?;
        let path = project.join("profiles");
        check_directory(&path, create)?;
        Ok(path)
    }

    fn profile_path(&self, name: &str, create: bool) -> Result<PathBuf, StoreError> {
        validate_name(name)?;
        Ok(self
            .profiles_directory(create)?
            .join(format!("{name}.toml")))
    }

    pub fn load(&self, name: &str) -> Result<ProfileDocument, StoreError> {
        let path = self.profile_path(name, false)?;
        let source = read_profile(&path)?;
        let document = ProfileDocument::parse(&source).map_err(|_| StoreError::InvalidProfile)?;
        if document.summary().scope != self.scope() || document.summary().name != name {
            return Err(StoreError::InvalidProfile);
        }
        Ok(document)
    }

    pub fn list(&self) -> Result<ProfileListing, StoreError> {
        let mut listing = ProfileListing {
            profiles: Vec::new(),
            skipped: 0,
        };
        let directory = match self.profiles_directory(false) {
            Ok(path) => path,
            Err(StoreError::NotFound) => return Ok(listing),
            Err(error) => return Err(error),
        };
        let mut bytes = 0;
        for (index, entry) in fs::read_dir(directory).map_err(io)?.enumerate() {
            if index >= 512 {
                return Err(StoreError::Limit);
            }
            let entry = entry.map_err(io)?;
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "toml") {
                continue;
            }
            let metadata = fs::symlink_metadata(&path).map_err(io)?;
            bytes += metadata.len().min(MAX_PROFILE_BYTES as u64 + 1);
            if bytes > 8 * 1024 * 1024 {
                return Err(StoreError::Limit);
            }
            let profile = path
                .file_stem()
                .and_then(|name| name.to_str())
                .ok_or(StoreError::InvalidName)
                .and_then(|name| self.load(name));
            match profile {
                Ok(profile) => listing.profiles.push(profile.summary().clone()),
                Err(StoreError::Io) => return Err(StoreError::Io),
                Err(_) => listing.skipped += 1,
            }
        }
        listing.profiles.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(listing)
    }

    pub fn create(&self, name: &str) -> Result<ProfileSummary, StoreError> {
        let path = self.profile_path(name, true)?;
        let document = ProfileDocument::create(name, self.scope(), &[AgentId::Claude])
            .map_err(|_| StoreError::InvalidProfile)?;
        publish(&path, document.to_toml().as_bytes())?;
        Ok(document.summary().clone())
    }

    pub fn duplicate(&self, name: &str, new_name: &str) -> Result<ProfileSummary, StoreError> {
        let path = self.profile_path(new_name, false)?;
        let document = self
            .load(name)?
            .duplicate(new_name)
            .map_err(|_| StoreError::InvalidProfile)?;
        publish(&path, document.to_toml().as_bytes())?;
        Ok(document.summary().clone())
    }

    pub fn rename(&self, name: &str, new_name: &str) -> Result<ProfileSummary, StoreError> {
        let destination = self.profile_path(new_name, false)?;
        let original = self.load(name)?;
        if name == new_name {
            return Ok(original.summary().clone());
        }
        ensure_absent(&destination)?;
        let document = original
            .duplicate(new_name)
            .map_err(|_| StoreError::InvalidProfile)?;
        let backups = self.directory("backups", true)?;
        let backup_profiles = self.backup_directory(&unique_directory(&backups)?)?;
        publish(
            &backup_profiles.join(format!("{name}.toml")),
            original.to_toml().as_bytes(),
        )?;
        publish(&destination, document.to_toml().as_bytes())?;
        let source = self.profile_path(name, false)?;
        // Refuse to remove a file changed since the backup was made.
        let removal = read_profile(&source).and_then(|current| {
            if current != original.to_toml() {
                return Err(StoreError::Io);
            }
            fs::remove_file(source).map_err(io)
        });
        if let Err(error) = removal {
            fs::remove_file(destination).map_err(|_| StoreError::RecoveryRequired)?;
            return Err(error);
        }
        Ok(document.summary().clone())
    }
}

pub(crate) fn validate_name(name: &str) -> Result<(), StoreError> {
    ProfileDocument::create(name, Scope::Global, &[AgentId::Claude])
        .map_err(|_| StoreError::InvalidName)?;
    let base = name.split('.').next().unwrap_or_default();
    let device = matches!(base, "con" | "prn" | "aux" | "nul")
        || (base.len() == 4
            && (base.starts_with("com") || base.starts_with("lpt"))
            && matches!(base.as_bytes()[3], b'1'..=b'9'));
    if name.ends_with('.') || device {
        return Err(StoreError::InvalidName);
    }
    Ok(())
}

pub(crate) fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

pub(crate) fn check_directory(path: &Path, create: bool) -> Result<(), StoreError> {
    // Check all existing ancestors, including junctions on Windows.
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(meta) if is_link(&meta) || !meta.is_dir() => return Err(StoreError::UnsafePath),
            Ok(_) => (),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(error) => return Err(io(error)),
        }
    }
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && create => {
            fs::create_dir(path).map_err(io)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Err(StoreError::NotFound),
        Err(error) => Err(io(error)),
    }
}

pub(crate) fn read_profile(path: &Path) -> Result<String, StoreError> {
    let meta = fs::symlink_metadata(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            StoreError::NotFound
        } else {
            io(error)
        }
    })?;
    if is_link(&meta) || !meta.is_file() {
        return Err(StoreError::UnsafePath);
    }
    if meta.len() > MAX_PROFILE_BYTES as u64 {
        return Err(StoreError::Limit);
    }
    let mut source = String::new();
    File::open(path)
        .map_err(io)?
        .take(MAX_PROFILE_BYTES as u64 + 1)
        .read_to_string(&mut source)
        .map_err(|_| StoreError::InvalidProfile)?;
    if source.len() > MAX_PROFILE_BYTES {
        return Err(StoreError::Limit);
    }
    Ok(source)
}

fn ensure_absent(path: &Path) -> Result<(), StoreError> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Ok(_) => Err(StoreError::Exists),
        Err(error) => Err(io(error)),
    }
}

pub(crate) fn unique_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    format!(
        "{}-{}-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

pub(crate) fn unique_directory(parent: &Path) -> Result<PathBuf, StoreError> {
    let path = parent.join(unique_id());
    fs::create_dir(&path).map_err(io)?;
    Ok(path)
}

pub(crate) fn publish(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    ensure_absent(path)?;
    let temporary = path.with_file_name(format!(".{}.tmp", unique_id()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary).map_err(io)?;
    let result = (|| {
        file.write_all(bytes).map_err(io)?;
        file.sync_all().map_err(io)?;
        drop(file);
        fs::hard_link(&temporary, path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                StoreError::Exists
            } else {
                io(error)
            }
        })
    })();
    // The destination is already committed; cleanup failure must not report a false save failure.
    let _ = fs::remove_file(temporary);
    result
}

pub(crate) fn replace(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    let temporary = path.with_file_name(format!(".{}.tmp", unique_id()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary).map_err(io)?;
    let result = (|| {
        file.write_all(bytes).map_err(io)?;
        file.sync_all().map_err(io)?;
        drop(file);
        fs::rename(&temporary, path).map_err(io)
    })();
    let _ = fs::remove_file(temporary);
    result
}
