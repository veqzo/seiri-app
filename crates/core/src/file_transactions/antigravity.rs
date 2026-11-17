//! Fixed, explicitly scoped Antigravity `mcp_config.json` transactions (ADR 0034).
//! Publication and undo to recorded bytes use the guarded handle-relative rename.
//! There is no handle-bound unlink, so removing the live config fails closed.
use super::*;
use std::sync::Mutex;

const CONFIG: &str = "mcp_config.json";

pub(super) struct AntigravityScope {
    /// `None` for the detached state scope, which never opens the config home.
    roots: Option<AntigravityRoots>,
    skills: Mutex<BTreeMap<String, Dir>>,
    pub(super) identity: (u64, u64),
}

/// Trusted native roots. The order is Seiri, Antigravity, Claude, Codex, shared
/// agents and home.
pub struct AntigravityRoots {
    paths: [PathBuf; 6],
    identities: [(u64, u64); 6],
}

impl AntigravityRoots {
    /// Captures existing, no-follow roots and rejects overlap with the config root.
    pub fn capture(
        seiri: &Path,
        antigravity: &Path,
        claude: &Path,
        codex: &Path,
        agents: &Path,
        home: &Path,
    ) -> Result<Self, TransactionError> {
        let paths = [seiri, antigravity, claude, codex, agents, home].map(Path::to_owned);
        let identities = Self::validate(&paths)?;
        Ok(Self { paths, identities })
    }

    fn validate(paths: &[PathBuf; 6]) -> Result<[(u64, u64); 6], TransactionError> {
        let mut ids = [(0, 0); 6];
        for (index, path) in paths.iter().enumerate() {
            ids[index] = folder_identity(&safe_fs::open_root(path).map_err(unavailable)?)
                .map_err(unavailable)?;
        }
        if ids[1] == ids[5] {
            return Err(TransactionError::Invalid);
        }
        for index in [0, 2, 3, 4] {
            for ancestor in paths[index].ancestors() {
                let dir = safe_fs::open_root(ancestor).map_err(unavailable)?;
                if folder_identity(&dir).map_err(unavailable)? == ids[1] {
                    return Err(TransactionError::Invalid);
                }
            }
            for ancestor in paths[1].ancestors() {
                let dir = safe_fs::open_root(ancestor).map_err(unavailable)?;
                if folder_identity(&dir).map_err(unavailable)? == ids[index] {
                    return Err(TransactionError::Invalid);
                }
            }
        }
        Ok(ids)
    }

    pub(crate) fn seiri_path(&self) -> &Path {
        &self.paths[0]
    }

    /// Revalidates every bound root before using a snapshot.
    pub fn recheck(&self) -> Result<(), TransactionError> {
        if Self::validate(&self.paths)? != self.identities {
            return Err(TransactionError::Conflict);
        }
        Ok(())
    }

    /// Reads only the fixed config file into a bounded zeroized buffer.
    pub fn read_config(&self) -> Result<Option<Zeroizing<Vec<u8>>>, TransactionError> {
        self.recheck()?;
        let root = safe_fs::open_root(&self.paths[1]).map_err(unavailable)?;
        if folder_identity(&root).map_err(unavailable)? != self.identities[1] {
            return Err(TransactionError::Conflict);
        }
        let bytes = match safe_fs::read_antigravity_config(&root) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) if error.kind() == io::ErrorKind::FileTooLarge => {
                return Err(TransactionError::Limit);
            }
            Err(_) => return Err(TransactionError::Invalid),
        };
        self.recheck()?;
        Ok(bytes)
    }
}

impl FileTransactions {
    /// Native trusted roots only. This does not discover or activate a profile.
    pub fn open_antigravity_with_keys(
        roots: AntigravityRoots,
        keys: Arc<dyn Vault>,
    ) -> Result<Self, TransactionError> {
        roots.recheck()?;
        // The scope's agent folder takes the place of the Claude root.
        let mut transactions = Self::open(&roots.paths[0], &roots.paths[1])?;
        let identity = folder_identity(&transactions.claude).map_err(unavailable)?;
        if identity != roots.identities[1]
            || folder_identity(&transactions.seiri).map_err(unavailable)? != roots.identities[0]
        {
            return Err(TransactionError::Conflict);
        }
        transactions.keys = Some(keys);
        transactions.antigravity = Some(AntigravityScope {
            skills: Mutex::new(BTreeMap::new()),
            roots: Some(roots),
            identity,
        });
        Ok(transactions)
    }

    /// A fixed state-only scope for releasing ownership when the config home moved.
    /// It reads and writes only the Antigravity state in the Seiri root.
    pub(crate) fn open_detached_antigravity_state(
        seiri: &Path,
        claude: &Path,
        identity: (u64, u64),
        keys: Arc<dyn Vault>,
    ) -> Result<Self, TransactionError> {
        let mut store = Self::open_with_keys(seiri, claude, keys)?;
        store.antigravity = Some(AntigravityScope {
            skills: Mutex::new(BTreeMap::new()),
            roots: None,
            identity,
        });
        Ok(store)
    }

    pub(super) fn detached_antigravity(&self) -> bool {
        self.antigravity
            .as_ref()
            .is_some_and(|scope| scope.roots.is_none())
    }

    /// True when the pending record changes only the Antigravity state.
    pub(crate) fn pending_antigravity_state_only(&self) -> Result<bool, TransactionError> {
        if !self.detached_antigravity() {
            return Err(TransactionError::Invalid);
        }
        let pending = self.pending()?.ok_or(TransactionError::RecoveryRequired)?;
        if !self.matches_pending(&pending) {
            return Err(TransactionError::RecoveryRequired);
        }
        let archive = self.archive(&pending.id, false)?;
        Ok(archive
            .manifest
            .entries
            .iter()
            .all(|entry| entry.target == TargetFile::AntigravityState))
    }

    /// The identity that a pending Antigravity record bound, if one is pending.
    pub(crate) fn pending_antigravity_identity(
        &self,
    ) -> Result<Option<(u64, u64)>, TransactionError> {
        let Some(pending) = self.pending()? else {
            return Ok(None);
        };
        if pending.agent != Some(TransactionAgent::Antigravity) {
            return Ok(None);
        }
        Ok(Some(
            pending.identity.ok_or(TransactionError::RecoveryRequired)?,
        ))
    }

    pub(crate) fn has_antigravity_pending(&self) -> Result<bool, TransactionError> {
        Ok(self.pending_antigravity_identity()?.is_some())
    }

    /// Rechecks every bound root and returns the bound config folder.
    fn antigravity_root(&self) -> Result<Dir, TransactionError> {
        let scope = self.antigravity.as_ref().ok_or(TransactionError::Invalid)?;
        let roots = scope.roots.as_ref().ok_or(TransactionError::Invalid)?;
        roots.recheck()?;
        let root = safe_fs::open_root(&roots.paths[1]).map_err(unavailable)?;
        if folder_identity(&root).map_err(unavailable)? != scope.identity {
            return Err(TransactionError::Conflict);
        }
        Ok(root)
    }

    /// Removing the live config has no handle-bound primitive, so a change that would
    /// remove it is refused before any backup record exists. Plaintext targets may go.
    pub(super) fn check_antigravity_changes(
        &self,
        changes: &[FileChange],
    ) -> Result<(), TransactionError> {
        if self.antigravity.is_some()
            && changes.iter().any(|change| {
                change.target == TargetFile::AntigravityMcpConfig
                    && change.replacement.is_none()
                    && change.expected.is_some()
            })
        {
            return Err(TransactionError::Conflict);
        }
        Ok(())
    }

    pub(super) fn read_antigravity(&self) -> Result<Option<Vec<u8>>, TransactionError> {
        let root = self.antigravity_root()?;
        match safe_fs::read_antigravity_config(&root) {
            Ok(mut bytes) => Ok(Some(std::mem::take(&mut *bytes))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) if error.kind() == io::ErrorKind::FileTooLarge => {
                Err(TransactionError::Limit)
            }
            Err(_) => Err(TransactionError::Invalid),
        }
    }

    /// Removes only the exact reserved temporary of a validated transaction.
    pub(super) fn clean_antigravity_temporary(&self, id: &str) -> Result<(), TransactionError> {
        let root = self.antigravity_root()?;
        let temporary = temporary_name(id)?;
        match root.symlink_metadata(&temporary) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(unavailable(error)),
            Ok(metadata) => {
                if !metadata.is_file()
                    || metadata.is_symlink()
                    || cap_fs_ext::MetadataExt::nlink(&metadata) != 1
                {
                    return Err(TransactionError::Invalid);
                }
                #[cfg(windows)]
                {
                    use cap_std::fs::MetadataExt;
                    if metadata.file_attributes() & 0x400 != 0 {
                        return Err(TransactionError::Invalid);
                    }
                }
                drop(self.antigravity_root()?);
                root.remove_file(&temporary).map_err(unavailable)
            }
        }
    }

    /// Publishes `bytes` only while the config still holds `expected`. `None` never
    /// removes the live config; it fails closed.
    pub(super) fn write_antigravity_with(
        &self,
        bytes: Option<&[u8]>,
        expected: &Option<Vec<u8>>,
        after_flush: impl FnOnce(),
    ) -> Result<(), TransactionError> {
        let pending = self.pending()?.ok_or(TransactionError::RecoveryRequired)?;
        if !self.matches_pending(&pending) {
            return Err(TransactionError::RecoveryRequired);
        }
        let Some(bytes) = bytes else {
            return Err(TransactionError::Conflict);
        };
        let root = self.antigravity_root()?;
        let temporary = temporary_name(&pending.id)?;
        let mut options = OpenOptions::new();
        options
            .write(true)
            .create_new(true)
            .follow(FollowSymlinks::No);
        #[cfg(unix)]
        {
            use cap_std::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = root.open_with(&temporary, &options).map_err(unavailable)?;
        let result = (|| {
            file.write_all(bytes).map_err(unavailable)?;
            file.sync_all().map_err(unavailable)?;
            drop(file);
            after_flush();
            // Rechecks the expected bytes and the bound roots right before the rename.
            self.check_target(&TargetFile::AntigravityMcpConfig, expected)?;
            root.rename(&temporary, &root, CONFIG).map_err(unavailable)
        })();
        if result.is_err() {
            // A failed cleanup leaves the reserved entry for recovery to handle.
            let _ = self.clean_antigravity_temporary(&pending.id);
        }
        result
    }

    pub(crate) fn antigravity_skill_identities(
        &self,
    ) -> Result<BTreeMap<String, (u64, u64)>, TransactionError> {
        let Some(scope) = &self.antigravity else {
            return Ok(BTreeMap::new());
        };
        scope
            .skills
            .lock()
            .map_err(|_| TransactionError::Unavailable)?
            .iter()
            .map(|(name, dir)| Ok((name.clone(), folder_identity(dir).map_err(unavailable)?)))
            .collect()
    }

    pub(crate) fn bind_antigravity_skills(
        &self,
        bindings: &BTreeMap<String, (u64, u64)>,
    ) -> Result<(), TransactionError> {
        if bindings.is_empty() {
            Ok(())
        } else {
            Err(TransactionError::Conflict)
        }
    }

    pub(crate) fn apply_antigravity_named(
        &self,
        id: String,
        changes: Vec<FileChange>,
        new_skills: &BTreeSet<String>,
        finalize: impl FnOnce(
            &BTreeMap<String, (u64, u64)>,
            &mut Vec<FileChange>,
        ) -> Result<(), TransactionError>,
    ) -> Result<TransactionRecord, TransactionError> {
        self.apply_antigravity_named_with(id, changes, new_skills, finalize, |_| Ok(()))
    }

    pub(crate) fn apply_antigravity_named_with(
        &self,
        id: String,
        mut changes: Vec<FileChange>,
        new_skills: &BTreeSet<String>,
        finalize: impl FnOnce(
            &BTreeMap<String, (u64, u64)>,
            &mut Vec<FileChange>,
        ) -> Result<(), TransactionError>,
        before_write: impl FnMut(usize) -> Result<(), TransactionError>,
    ) -> Result<TransactionRecord, TransactionError> {
        let _lock = self.lock()?;
        if self.has_pending()? {
            return Err(TransactionError::RecoveryRequired);
        }
        validate_changes(&changes)?;
        self.check_scope(&changes)?;
        for change in &changes {
            self.check_target(&change.target, &change.expected)?;
        }
        let retained = self.antigravity_skill_identities()?;
        let names: BTreeSet<_> = retained.keys().chain(new_skills.iter()).collect();
        if names.len() > 512 {
            return Err(TransactionError::Limit);
        }
        for name in new_skills {
            validate_name(name).map_err(|_| TransactionError::Invalid)?;
        }
        if !new_skills.is_empty() {
            return Err(TransactionError::Invalid);
        }
        finalize(&self.antigravity_skill_identities()?, &mut changes)?;
        self.apply_locked(id, changes, false, before_write)
    }

    /// Where a plaintext target of this scope lives.
    pub(super) fn antigravity_location(
        &self,
        target: &TargetFile,
    ) -> Result<Option<(Dir, PathBuf)>, TransactionError> {
        if self.detached_antigravity() {
            return if *target == TargetFile::AntigravityState {
                Ok(Some((
                    self.seiri.try_clone().map_err(unavailable)?,
                    target.path()?,
                )))
            } else {
                Err(TransactionError::Invalid)
            };
        }
        match target {
            TargetFile::AntigravityState => Ok(Some((
                self.seiri.try_clone().map_err(unavailable)?,
                target.path()?,
            ))),
            TargetFile::AntigravityInstructions => {
                Ok(Some((self.antigravity_root()?, target.path()?)))
            }
            TargetFile::AntigravitySkill { name, components } => {
                let root = self.antigravity_root()?;
                let scope = self.antigravity.as_ref().ok_or(TransactionError::Invalid)?;
                let held = scope
                    .skills
                    .lock()
                    .map_err(|_| TransactionError::Unavailable)?;
                if let Some(bound) = held.get(name) {
                    let skills = child(&root, "skills", false)?;
                    let named = child(&skills, name, false)?;
                    if folder_identity(&named).map_err(unavailable)?
                        != folder_identity(bound).map_err(unavailable)?
                    {
                        return Err(TransactionError::Conflict);
                    }
                    Ok(Some((
                        bound.try_clone().map_err(unavailable)?,
                        components.iter().collect(),
                    )))
                } else {
                    Ok(Some((root, target.path()?)))
                }
            }
            _ => Err(TransactionError::Invalid),
        }
    }

    /// An existing same-name entry is foreign unless the active state owns it.
    /// Empty folders are not evidence of ownership and are never silently adopted.
    pub(crate) fn antigravity_skill_exists(&self, name: &str) -> Result<bool, TransactionError> {
        validate_name(name).map_err(|_| TransactionError::Invalid)?;
        let root = self.antigravity_root()?;
        let skills = match root.symlink_metadata("skills") {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(unavailable(error)),
            Ok(_) => child(&root, "skills", false).map_err(|_| TransactionError::Invalid)?,
        };
        match skills.symlink_metadata(name) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(unavailable(error)),
            Ok(_) => Ok(true),
        }
    }

    /// Explicit lost-key acknowledgement. Rolls back the plaintext targets of a
    /// pending record, never opens or decrypts the live config and keeps the shared
    /// key marker. The pending pointer is cleared last.
    pub fn release_antigravity_pending(&self, acknowledge: bool) -> Result<(), TransactionError> {
        if !acknowledge || self.antigravity.is_none() || self.detached_antigravity() {
            return Err(TransactionError::Invalid);
        }
        let _lock = self.lock()?;
        self.check_antigravity_state()?;
        let Some(pending) = self.pending()? else {
            return Ok(());
        };
        if !self.matches_pending(&pending) {
            return Err(TransactionError::RecoveryRequired);
        }
        let archive = self.archive(&pending.id, false)?;
        if !self.backup_key_unreadable()? {
            return Err(TransactionError::Conflict);
        }
        let completed = marker(&archive.record, "completed")?;
        if completed && marker(&archive.record, "rolled-back")? {
            return Err(TransactionError::RecoveryRequired);
        }
        self.clean_antigravity_temporary(&pending.id)?;
        if !marker(&archive.record, RELEASED)? {
            if !completed {
                let (_, changes) = self
                    .load_with(&pending.id, true)
                    .map_err(|_| TransactionError::RecoveryRequired)?;
                self.rollback(&changes)
                    .map_err(|_| TransactionError::RecoveryRequired)?;
            }
            publish(&archive.record, RELEASED, b"1")?;
        }
        self.clear_pending()
    }
}

fn temporary_name(id: &str) -> Result<String, TransactionError> {
    if !valid_id(id) {
        return Err(TransactionError::Invalid);
    }
    Ok(format!(".seiri-antigravity-{id}.tmp"))
}
