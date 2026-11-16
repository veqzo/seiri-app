//! Fixed, explicitly scoped Antigravity `mcp_config.json` transactions (ADR 0034).
//! Publication and undo to recorded bytes use the guarded handle-relative rename.
//! There is no handle-bound unlink, so removing the live config fails closed.
use super::*;

const CONFIG: &str = "mcp_config.json";

pub(super) struct AntigravityScope {
    roots: AntigravityRoots,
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
        transactions.antigravity = Some(AntigravityScope { roots, identity });
        Ok(transactions)
    }

    /// True when the shared pending pointer belongs to an Antigravity record.
    pub(crate) fn has_antigravity_pending(&self) -> Result<bool, TransactionError> {
        Ok(self
            .pending()?
            .is_some_and(|pending| pending.agent == Some(TransactionAgent::Antigravity)))
    }

    /// Rechecks every bound root and returns the bound config folder.
    fn antigravity_root(&self) -> Result<Dir, TransactionError> {
        let scope = self.antigravity.as_ref().ok_or(TransactionError::Invalid)?;
        scope.roots.recheck()?;
        let root = safe_fs::open_root(&scope.roots.paths[1]).map_err(unavailable)?;
        if folder_identity(&root).map_err(unavailable)? != scope.identity {
            return Err(TransactionError::Conflict);
        }
        Ok(root)
    }

    /// Removing the live config has no handle-bound primitive, so a change that would
    /// remove it is refused before any backup record exists.
    pub(super) fn check_antigravity_changes(
        &self,
        changes: &[FileChange],
    ) -> Result<(), TransactionError> {
        if self.antigravity.is_some()
            && changes
                .iter()
                .any(|change| change.replacement.is_none() && change.expected.is_some())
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

    /// Explicit lost-key acknowledgement. Never opens or decrypts the live config and
    /// keeps the shared key marker. The pending pointer is cleared last.
    pub fn release_antigravity_pending(&self, acknowledge: bool) -> Result<(), TransactionError> {
        if !acknowledge || self.antigravity.is_none() {
            return Err(TransactionError::Invalid);
        }
        let _lock = self.lock()?;
        self.refuse_antigravity_state()?;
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
        if marker(&archive.record, "completed")? && marker(&archive.record, "rolled-back")? {
            return Err(TransactionError::RecoveryRequired);
        }
        self.clean_antigravity_temporary(&pending.id)?;
        if !marker(&archive.record, RELEASED)? {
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
