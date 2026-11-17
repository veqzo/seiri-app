//! Project scope of the file transaction ([ADR 0027]): targets resolve below a
//! registered project folder, and every step reopens that folder and checks its file ID.
use super::{
    child, known, marker, publish, unavailable, valid_id, FileChange, FileTransactions, TargetFile,
    TransactionError, TransactionRecord,
};
use crate::{backup_crypto::Vault, profile_store::unique_id, safe_fs};
use cap_fs_ext::{DirExt, MetadataExt};
use cap_std::fs::Dir;
use std::{
    collections::BTreeSet,
    io,
    path::{Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

/// A registered project folder and the file ID that the registration check read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ProjectScope {
    pub(crate) id: String,
    pub(crate) path: PathBuf,
    pub(crate) identity: (u64, u64),
}

/// The four folders that a project activation may create, in creation order.
pub(crate) const PROJECT_FOLDERS: [&str; 4] = [
    ".claude",
    ".claude/skills",
    ".claude/agents",
    ".claude/commands",
];

pub(crate) fn valid_project_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Device and inode on Unix, volume serial and file index on Windows, from the open handle.
pub(crate) fn folder_identity(dir: &Dir) -> io::Result<(u64, u64)> {
    let metadata = dir.dir_metadata()?;
    Ok((metadata.dev(), metadata.ino()))
}

impl FileTransactions {
    /// `scope` comes from the project store, never from IPC.
    pub(crate) fn open_project(
        seiri_root: &Path,
        claude_root: &Path,
        scope: ProjectScope,
    ) -> Result<Self, TransactionError> {
        if !valid_project_id(&scope.id) {
            return Err(TransactionError::Invalid);
        }
        let transactions = Self {
            project: Some(scope),
            ..Self::open(seiri_root, claude_root)?
        };
        drop(transactions.claude_folder(false)?);
        Ok(transactions)
    }

    /// Also admits `mcpConfig` for the project member of `~/.claude.json` ([ADR 0027]).
    pub(crate) fn open_project_with_keys(
        seiri_root: &Path,
        claude_root: &Path,
        scope: ProjectScope,
        keys: Arc<dyn Vault>,
    ) -> Result<Self, TransactionError> {
        let home = claude_root.parent().ok_or(TransactionError::Unavailable)?;
        Ok(Self {
            home: Some(safe_fs::open_root(home).map_err(unavailable)?),
            keys: Some(keys),
            ..Self::open_project(seiri_root, claude_root, scope)?
        })
    }

    /// The exit when a project record cannot be recovered or undone because its folder
    /// moved, was deleted or became unsafe. It changes only Seiri's own files: a pending
    /// record of this project gets its state side rolled back and is marked `released`,
    /// and an active state moves into a backup record. Project files stay as they are and
    /// count as unmanaged afterwards.
    pub(crate) fn release_project(
        seiri_root: &Path,
        claude_root: &Path,
        id: &str,
    ) -> Result<(), TransactionError> {
        let transactions = Self::detached(seiri_root, claude_root, id)?;
        let _lock = transactions.lock()?;
        if let Some(pending) = transactions.pending()? {
            if pending.project.as_deref() != Some(id) {
                return Err(TransactionError::RecoveryRequired);
            }
            transactions.release_pending(&pending.id)?;
        }
        let Some(state) = transactions.read(&TargetFile::ActivationState)? else {
            return Ok(());
        };
        let change = FileChange {
            target: TargetFile::ActivationState,
            expected: Some(state),
            replacement: None,
        };
        transactions
            .apply_locked(unique_id(), vec![change], false, |_| Ok(()))
            .map(|_| ())
    }

    /// The bytes of a project's `activation-state.json`, for display. Takes no lock.
    pub(crate) fn project_state(
        seiri_root: &Path,
        claude_root: &Path,
        id: &str,
    ) -> Result<Option<Vec<u8>>, TransactionError> {
        Self::detached(seiri_root, claude_root, id)?.read(&TargetFile::ActivationState)
    }

    /// Detached scope: an empty path never opens, so no step can reach the project folder.
    fn detached(seiri_root: &Path, claude_root: &Path, id: &str) -> Result<Self, TransactionError> {
        if !valid_project_id(id) {
            return Err(TransactionError::Invalid);
        }
        Ok(Self {
            project: Some(ProjectScope {
                id: id.to_owned(),
                path: PathBuf::new(),
                identity: (0, 0),
            }),
            ..Self::open(seiri_root, claude_root)?
        })
    }

    fn release_pending(&self, id: &str) -> Result<(), TransactionError> {
        let (record, changes) = self
            .load_with(id, true)
            .map_err(|_| TransactionError::RecoveryRequired)?;
        if !marker(&record, "completed")? {
            if let Some(change) = changes
                .iter()
                .find(|change| change.target == TargetFile::ActivationState)
            {
                let current = Zeroizing::new(self.read(&change.target)?);
                if *current != change.expected {
                    if !known(change, &current) {
                        return Err(TransactionError::Conflict);
                    }
                    self.write(&change.target, change.expected.as_deref(), &current)?;
                }
            }
            if !marker(&record, super::PROJECT_RELEASED)? {
                publish(&record, super::PROJECT_RELEASED, b"1")
                    .map_err(|_| TransactionError::RecoveryRequired)?;
            }
        }
        self.clear_pending()
    }

    pub(super) fn project_id(&self) -> Option<&str> {
        self.project.as_ref().map(|scope| scope.id.as_str())
    }

    /// The pending record's project, so recovery can open the right scope.
    pub(crate) fn pending_project(&self) -> Result<Option<String>, TransactionError> {
        let pending = self.pending()?;
        if pending
            .as_ref()
            .is_some_and(|pending| pending.agent.is_some())
        {
            return Err(TransactionError::RecoveryRequired);
        }
        Ok(pending.and_then(|pending| pending.project))
    }

    /// Runs `check` under the lock, right before the transaction starts.
    pub(crate) fn apply_checked(
        &self,
        id: String,
        changes: Vec<FileChange>,
        check: impl FnOnce() -> Result<(), TransactionError>,
    ) -> Result<TransactionRecord, TransactionError> {
        let _lock = self.lock()?;
        check()?;
        self.apply_locked(id, changes, false, |_| Ok(()))
    }

    pub(super) fn check_scope(&self, changes: &[FileChange]) -> Result<(), TransactionError> {
        for change in changes {
            self.admit_target(&change.target)?;
        }
        if self.project.is_some()
            && changes.iter().any(|change| match change.target {
                TargetFile::SkillLink { .. } => true,
                TargetFile::McpConfig => {
                    self.keys.is_none()
                        || !crate::mcp_overlay::project_os_supported(std::env::consts::OS)
                }
                _ => false,
            })
        {
            return Err(TransactionError::Invalid);
        }
        Ok(())
    }

    /// The folder handle and relative path of a file target in this scope; `None`
    /// when `<project>/.claude` is missing and `create` is false.
    pub(super) fn location(
        &self,
        target: &TargetFile,
        create: bool,
    ) -> Result<Option<(Dir, PathBuf)>, TransactionError> {
        self.admit_target(target)?;
        if matches!(
            target,
            TargetFile::CodexMcpConfig | TargetFile::AntigravityMcpConfig
        ) {
            return Err(TransactionError::Invalid);
        }
        if matches!(
            target,
            TargetFile::CodexState
                | TargetFile::CodexInstructions
                | TargetFile::CodexSkill { .. }
                | TargetFile::CodexSkillLink { .. }
        ) {
            return self.codex_location(target);
        }
        if matches!(
            target,
            TargetFile::AntigravityState
                | TargetFile::AntigravityInstructions
                | TargetFile::AntigravitySkill { .. }
        ) {
            return self.antigravity_location(target);
        }
        let path = target.path()?;
        let Some(scope) = &self.project else {
            let root = if *target == TargetFile::ActivationState {
                &self.seiri
            } else {
                &self.claude
            };
            return Ok(Some((root.try_clone().map_err(unavailable)?, path)));
        };
        match target {
            TargetFile::ActivationState => {
                let state = safe_fs::open_dir(&self.seiri, &Path::new("projects").join(&scope.id))
                    .map_err(unavailable)?;
                Ok(Some((state, path)))
            }
            TargetFile::Instructions => Ok(Some((
                self.project_root()?,
                PathBuf::from("CLAUDE.local.md"),
            ))),
            TargetFile::Settings => Ok(self
                .claude_folder(create)?
                .map(|dir| (dir, PathBuf::from("settings.local.json")))),
            TargetFile::Agent { .. } | TargetFile::Command { .. } | TargetFile::Skill { .. } => {
                Ok(self.claude_folder(create)?.map(|dir| (dir, path)))
            }
            TargetFile::SkillLink { .. }
            | TargetFile::McpConfig
            | TargetFile::CodexMcpConfig
            | TargetFile::AntigravityMcpConfig
            | TargetFile::CodexState
            | TargetFile::CodexInstructions
            | TargetFile::CodexSkill { .. }
            | TargetFile::CodexSkillLink { .. }
            | TargetFile::AntigravityState
            | TargetFile::AntigravityInstructions
            | TargetFile::AntigravitySkill { .. } => Err(TransactionError::Invalid),
        }
    }

    /// True when anything exists at the item path: the skill folder or the `.md` file.
    pub(crate) fn project_item_exists(
        &self,
        target: &TargetFile,
    ) -> Result<bool, TransactionError> {
        let path = target.path()?;
        let item = match target {
            TargetFile::Skill { name, .. } => Path::new("skills").join(name),
            TargetFile::Agent { .. } | TargetFile::Command { .. } => path,
            _ => return Err(TransactionError::Invalid),
        };
        let Some(claude) = self.claude_folder(false)? else {
            return Ok(false);
        };
        let (folder, name) = match (item.parent(), item.file_name()) {
            (Some(folder), Some(name)) => (folder, name),
            _ => return Err(TransactionError::Invalid),
        };
        let folder = match safe_fs::open_dir(&claude, folder) {
            Ok(folder) => folder,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(_) => return Err(TransactionError::Invalid),
        };
        match folder.symlink_metadata(name) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(_) => Err(TransactionError::Invalid),
        }
    }

    /// The entries of [`PROJECT_FOLDERS`] that do not exist yet.
    pub(crate) fn missing_project_folders(&self) -> Result<Vec<&'static str>, TransactionError> {
        let root = self.project_root()?;
        let mut missing = Vec::new();
        for folder in PROJECT_FOLDERS {
            match safe_fs::open_dir(&root, Path::new(folder)) {
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => missing.push(folder),
                Err(_) => return Err(TransactionError::Invalid),
            }
        }
        Ok(missing)
    }

    /// Deletes leftover `.seiri-<id>.tmp` files of record `id` in its target folders;
    /// they can hold `settings.local.json` values. Global scope: no-op.
    pub(super) fn clean_temporaries(
        &self,
        changes: &[FileChange],
        id: &str,
    ) -> Result<(), TransactionError> {
        if self.codex.is_some() {
            return self.clean_codex_temporary(id);
        }
        if self.antigravity.is_some() {
            return if self.detached_antigravity() {
                Ok(())
            } else {
                self.clean_antigravity_temporary(id)
            };
        }
        if self.project.is_none() {
            return Ok(());
        }
        let window = Window::of(id).ok_or(TransactionError::RecoveryRequired)?;
        let recovery = |_| TransactionError::RecoveryRequired;
        let mut seen = BTreeSet::new();
        for change in changes {
            if change.target == TargetFile::ActivationState {
                continue;
            }
            let Some((root, path)) = self.location(&change.target, false).map_err(recovery)? else {
                continue;
            };
            let parent = path.parent().ok_or(TransactionError::RecoveryRequired)?;
            let key = (change.target == TargetFile::Instructions, parent.to_owned());
            if !seen.insert(key) {
                continue;
            }
            match safe_fs::open_dir(&root, parent) {
                Ok(dir) => remove_temporaries(&dir, &window)?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(_) => return Err(TransactionError::RecoveryRequired),
            }
        }
        Ok(())
    }

    /// Reopens the registered folder with no-follow and requires the same file ID.
    fn project_root(&self) -> Result<Dir, TransactionError> {
        let scope = self.project.as_ref().ok_or(TransactionError::Invalid)?;
        if scope.path.as_os_str().is_empty() {
            return Err(TransactionError::Invalid);
        }
        let root = safe_fs::open_root(&scope.path).map_err(|_| TransactionError::Conflict)?;
        if folder_identity(&root).map_err(unavailable)? != scope.identity {
            return Err(TransactionError::Conflict);
        }
        Ok(root)
    }

    fn claude_folder(&self, create: bool) -> Result<Option<Dir>, TransactionError> {
        let root = self.project_root()?;
        match root.open_dir_nofollow(".claude") {
            Ok(dir) => safe_fs::checked_directory(dir)
                .map(Some)
                .map_err(|_| TransactionError::Invalid),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if create {
                    child(&root, ".claude", true).map(Some)
                } else {
                    Ok(None)
                }
            }
            Err(_) => Err(TransactionError::Invalid),
        }
    }
}

/// Temporary names and record IDs both come from `unique_id`: time, process, counter.
/// A leftover of the record has the same process and a time from the record start
/// to now, so a committed file with a Seiri-like name is kept.
struct Window {
    process: u64,
    start: u128,
    end: u128,
}
impl Window {
    fn of(id: &str) -> Option<Self> {
        let (start, process) = parts(id)?;
        let end = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_nanos();
        Some(Self {
            process,
            start,
            end,
        })
    }
    fn contains(&self, id: &str) -> bool {
        parts(id).is_some_and(|(time, process)| {
            process == self.process && (self.start..=self.end).contains(&time)
        })
    }
}

fn parts(id: &str) -> Option<(u128, u64)> {
    if !valid_id(id) {
        return None;
    }
    let mut parts = id.split('-');
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

fn remove_temporaries(dir: &Dir, window: &Window) -> Result<(), TransactionError> {
    let recovery = |_| TransactionError::RecoveryRequired;
    for entry in dir.entries().map_err(recovery)? {
        let name = entry.map_err(recovery)?.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let temporary = name
            .strip_prefix(".seiri-")
            .and_then(|rest| rest.strip_suffix(".tmp"))
            .is_some_and(|id| window.contains(id));
        if !temporary {
            continue;
        }
        let metadata = dir.symlink_metadata(name).map_err(recovery)?;
        if metadata.is_file() && !metadata.is_symlink() {
            dir.remove_file(name).map_err(recovery)?;
        }
    }
    Ok(())
}
