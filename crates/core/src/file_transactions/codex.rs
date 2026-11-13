//! Fixed, explicitly scoped Codex config transactions (ADR 0030).
use super::*;

pub(super) struct CodexScope {
    path: PathBuf,
    pub(super) identity: (u64, u64),
}

impl FileTransactions {
    /// Native trusted roots only. This does not discover or activate a profile.
    pub fn open_codex_with_keys(
        seiri_root: &Path,
        codex_root: &Path,
        keys: Arc<dyn Vault>,
    ) -> Result<Self, TransactionError> {
        let mut transactions = Self::open(seiri_root, codex_root)?;
        let identity = folder_identity(&transactions.claude).map_err(unavailable)?;
        if identity == folder_identity(&transactions.seiri).map_err(unavailable)? {
            return Err(TransactionError::Invalid);
        }
        transactions.codex = Some(CodexScope {
            path: codex_root.to_owned(),
            identity,
        });
        transactions.keys = Some(keys);
        Ok(transactions)
    }

    pub(super) fn agent(&self) -> Option<TransactionAgent> {
        self.codex.as_ref().map(|_| TransactionAgent::Codex)
    }

    pub(super) fn scope_identity(&self) -> Option<(u64, u64)> {
        self.codex
            .as_ref()
            .map(|scope| scope.identity)
            .or_else(|| self.project.as_ref().map(|scope| scope.identity))
    }

    pub(super) fn matches_pending(&self, pending: &Pending) -> bool {
        pending.agent == self.agent()
            && pending.project.as_deref() == self.project_id()
            && pending.identity == self.scope_identity()
    }

    pub(super) fn admit_target(&self, target: &TargetFile) -> Result<(), TransactionError> {
        if self.codex.is_some() != (*target == TargetFile::CodexMcpConfig) {
            return Err(TransactionError::Invalid);
        }
        Ok(())
    }

    pub(super) fn validate_manifest_scope(
        &self,
        manifest: &Manifest,
    ) -> Result<(), TransactionError> {
        let valid = if self.codex.is_some() {
            manifest.version == 8
                && manifest.agent == self.agent()
                && manifest.identity == self.scope_identity()
                && manifest.project.is_none()
                && manifest.entries.len() == 1
                && manifest.entries[0].target == TargetFile::CodexMcpConfig
        } else {
            matches!(manifest.version, 1..=7)
                && manifest.agent.is_none()
                && manifest.identity.is_none()
                && (manifest.version >= 6) == manifest.project.is_some()
                && manifest.project.as_deref() == self.project_id()
        };
        if valid {
            Ok(())
        } else {
            Err(TransactionError::Invalid)
        }
    }

    fn codex_root(&self) -> Result<Dir, TransactionError> {
        let scope = self.codex.as_ref().ok_or(TransactionError::Invalid)?;
        let root = safe_fs::open_root(&scope.path).map_err(unavailable)?;
        if folder_identity(&root).map_err(unavailable)? != scope.identity {
            return Err(TransactionError::Conflict);
        }
        Ok(root)
    }

    pub(super) fn read_codex(&self) -> Result<Option<Vec<u8>>, TransactionError> {
        let root = self.codex_root()?;
        match safe_fs::read_codex_config(&root) {
            Ok(mut bytes) => Ok(Some(std::mem::take(&mut *bytes))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) if error.kind() == io::ErrorKind::FileTooLarge => {
                Err(TransactionError::Limit)
            }
            Err(_) => Err(TransactionError::Invalid),
        }
    }

    pub(super) fn clean_codex_temporary(&self, id: &str) -> Result<(), TransactionError> {
        let root = self.codex_root()?;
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
                drop(self.codex_root()?);
                root.remove_file(&temporary).map_err(unavailable)
            }
        }
    }

    pub(super) fn write_codex_with(
        &self,
        bytes: Option<&[u8]>,
        expected: &Option<Vec<u8>>,
        after_flush: impl FnOnce(),
    ) -> Result<(), TransactionError> {
        let pending = self.pending()?.ok_or(TransactionError::RecoveryRequired)?;
        if !self.matches_pending(&pending) {
            return Err(TransactionError::RecoveryRequired);
        }
        let root = self.codex_root()?;
        let Some(bytes) = bytes else {
            self.check_target(&TargetFile::CodexMcpConfig, expected)?;
            return match root.remove_file("config.toml") {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(unavailable(error)),
            };
        };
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
            self.check_target(&TargetFile::CodexMcpConfig, expected)?;
            root.rename(&temporary, &root, "config.toml")
                .map_err(unavailable)
        })();
        let _ = root.remove_file(&temporary);
        result
    }

    /// Explicit lost-key acknowledgement. Keeps live config and the shared key marker.
    pub fn release_codex_pending(&self, acknowledge: bool) -> Result<(), TransactionError> {
        if !acknowledge || self.codex.is_none() {
            return Err(TransactionError::Invalid);
        }
        let _lock = self.lock()?;
        let Some(pending) = self.pending()? else {
            return Ok(());
        };
        if !self.matches_pending(&pending) {
            return Err(TransactionError::RecoveryRequired);
        }
        let archive = self.archive(&pending.id)?;
        if !self.backup_key_unreadable()? {
            return Err(TransactionError::Conflict);
        }
        self.clean_codex_temporary(&pending.id)?;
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
    Ok(format!(".seiri-codex-{id}.tmp"))
}
