//! The `mcpConfig` target: `~/.claude.json` reads, writes, encrypted backup sides and
//! server-level undo (ADR 0026).
use super::{
    marker, publish, replace_file, FileChange, FileTransactions, TargetFile, TransactionArchive,
    TransactionError,
};
use crate::{backup_crypto, mcp_overlay, safe_fs};
use std::{borrow::Cow, io};
use zeroize::Zeroizing;

const NAME: &str = ".claude.json";
/// Published after the first key use. While it exists, a missing key is an error and
/// never a reason to create a second key next to unreadable records.
const KEY_MARKER: &str = "backup-key-in-use";

impl FileTransactions {
    pub(super) fn backup_key(&self, create: bool) -> Result<Zeroizing<[u8; 32]>, TransactionError> {
        let keys = self.keys.as_ref().ok_or(TransactionError::Keyring)?;
        let in_use = marker(&self.seiri, KEY_MARKER)?;
        let key = keys
            .backup_key(create && !in_use)
            .map_err(|_| TransactionError::Keyring)?;
        // Only the locked apply path creates keys; it also publishes the marker.
        if create && !in_use {
            publish(&self.seiri, KEY_MARKER, b"1")?;
        }
        Ok(key)
    }

    /// True when the backup key cannot be read. The MCP release requires it.
    pub(crate) fn backup_key_unreadable(&self) -> Result<bool, TransactionError> {
        match self.backup_key(false) {
            Ok(_) => Ok(false),
            Err(TransactionError::Keyring) => Ok(true),
            Err(error) => Err(error),
        }
    }

    /// Commits the state of this scope without MCP ownership as a record that undo
    /// refuses. Old encrypted sides stay unreadable. Run once per scope, then
    /// [`Self::release_mcp_marker`].
    pub(crate) fn release_mcp_record(
        &self,
        id: String,
        changes: Vec<FileChange>,
    ) -> Result<(), TransactionError> {
        let _lock = self.lock()?;
        if !self.backup_key_unreadable()? {
            return Err(TransactionError::Conflict);
        }
        self.apply_locked(id, changes, true, |_| Ok(())).map(|_| ())
    }

    /// A Codex drift release journals only state and is never undoable.
    pub(crate) fn release_codex_ownership_record(
        &self,
        id: String,
        change: FileChange,
    ) -> Result<(), TransactionError> {
        if self.codex.is_none() || self.detached_codex() || change.target != TargetFile::CodexState
        {
            return Err(TransactionError::Invalid);
        }
        let _lock = self.lock()?;
        self.apply_locked(id, vec![change], true, |_| Ok(()))
            .map(|_| ())
    }

    /// Removes the key marker, so the next MCP apply may create a new key. It runs after
    /// every scope was released; a repeated release finds no MCP ownership and ends here.
    pub(crate) fn release_mcp_marker(&self) -> Result<(), TransactionError> {
        self.release_mcp_marker_checked(|| {
            self.refuse_codex_state()?;
            self.refuse_antigravity_state()
        })
    }

    pub(crate) fn release_mcp_marker_checked(
        &self,
        check: impl FnOnce() -> Result<(), TransactionError>,
    ) -> Result<(), TransactionError> {
        let _lock = self.lock()?;
        if self.has_pending()? {
            return Err(TransactionError::RecoveryRequired);
        }
        if !self.backup_key_unreadable()? {
            return Err(TransactionError::Conflict);
        }
        check()?;
        match self.seiri.remove_file(KEY_MARKER) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(TransactionError::Unavailable),
        }
    }

    pub(crate) fn refuse_codex_state(&self) -> Result<(), TransactionError> {
        match self.seiri.symlink_metadata("codex-activation-state.json") {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(TransactionError::Unavailable),
            Ok(_) => Err(TransactionError::RecoveryRequired),
        }
    }

    /// Fails while an Antigravity state entry exists. Its contents are never opened.
    /// Entry points that cannot clear Antigravity ownership use it.
    pub(crate) fn refuse_antigravity_state(&self) -> Result<(), TransactionError> {
        match self
            .seiri
            .symlink_metadata("antigravity-activation-state.json")
        {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(TransactionError::Unavailable),
            Ok(_) => Err(TransactionError::RecoveryRequired),
        }
    }

    /// Fails closed unless the Antigravity state is absent or a plain file whose
    /// contents conform to this agent and format version. Used by the entry points that
    /// know how to release Antigravity ownership.
    pub(crate) fn check_antigravity_state(&self) -> Result<(), TransactionError> {
        let bytes = match safe_fs::read(
            &self.seiri,
            std::path::Path::new("antigravity-activation-state.json"),
            2 * 1024 * 1024,
        ) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(_) => return Err(TransactionError::RecoveryRequired),
        };
        crate::activation_apply::validate_antigravity_state(&bytes)
            .map_err(|_| TransactionError::RecoveryRequired)
    }

    fn home(&self) -> Result<&cap_std::fs::Dir, TransactionError> {
        self.home.as_ref().ok_or(TransactionError::Unavailable)
    }

    pub(super) fn read_mcp(&self) -> Result<Option<Vec<u8>>, TransactionError> {
        match safe_fs::read_mcp_config(self.home()?) {
            Ok(mut bytes) => Ok(Some(std::mem::take(&mut *bytes))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) if error.kind() == io::ErrorKind::FileTooLarge => {
                Err(TransactionError::Limit)
            }
            Err(_) => Err(TransactionError::Invalid),
        }
    }

    pub(super) fn write_mcp(
        &self,
        bytes: Option<&[u8]>,
        guard: impl FnOnce() -> Result<(), TransactionError>,
    ) -> Result<(), TransactionError> {
        replace_file(self.home()?, NAME, bytes, guard)
    }

    /// Turns a byte-level undo into a server-level undo when the file changed since
    /// the transaction. `change.expected` is the after side, `replacement` the before side.
    pub(super) fn merge_undo(&self, change: &mut FileChange) -> Result<(), TransactionError> {
        let mut current = Zeroizing::new(self.read_mcp()?);
        if *current == change.expected {
            return Ok(());
        }
        let now = current.as_deref().ok_or(TransactionError::Conflict)?;
        let key = match &self.project {
            Some(project) => Some(mcp_overlay::claude_key(
                project.path.to_str().ok_or(TransactionError::Invalid)?,
            )),
            None => None,
        };
        let scope = key
            .as_deref()
            .map_or(mcp_overlay::Scope::Global, mcp_overlay::Scope::project);
        let mut merged = mcp_overlay::revert(
            change.replacement.as_deref(),
            change.expected.as_deref(),
            now,
            scope,
        )
        .ok_or(TransactionError::Conflict)?;
        change.expected = current.take();
        change.replacement = Some(std::mem::take(&mut *merged));
        Ok(())
    }
}

impl TransactionArchive {
    pub(super) fn open_side(
        &self,
        index: usize,
        before: bool,
        target: &TargetFile,
        sealed: &[u8],
    ) -> Result<Vec<u8>, TransactionError> {
        let key = match self.key.get() {
            Some(key) => key,
            None => {
                let keys = self.keys.as_ref().ok_or(TransactionError::Keyring)?;
                let key = keys
                    .backup_key(false)
                    .map_err(|_| TransactionError::Keyring)?;
                self.key.get_or_init(|| key)
            }
        };
        let mut plain = if let Some(context) = config_context(target, &self.id, index, before) {
            backup_crypto::ConfigBackupContext::open(&context, key, sealed)
        } else {
            backup_crypto::open(key, &self.id, index, before, sealed)
        }
        .map_err(|_| TransactionError::Invalid)?;
        Ok(std::mem::take(&mut *plain))
    }
}

/// The bytes of one backup side as stored on disk.
pub(super) fn stored<'a>(
    key: Option<&[u8; 32]>,
    id: &str,
    index: usize,
    before: bool,
    target: &TargetFile,
    bytes: &'a [u8],
) -> Result<Cow<'a, [u8]>, TransactionError> {
    if !target.encrypted() {
        return Ok(Cow::Borrowed(bytes));
    }
    let key = key.ok_or(TransactionError::Keyring)?;
    let mut sealed = if let Some(context) = config_context(target, id, index, before) {
        context.seal(key, bytes)
    } else {
        backup_crypto::seal(key, id, index, before, bytes)
    }
    .map_err(|_| TransactionError::Unavailable)?;
    Ok(Cow::Owned(std::mem::take(&mut *sealed)))
}

/// The agent-bound BK2 context of a Codex or Antigravity config target. The legacy
/// Claude `mcpConfig` keeps its own envelope.
fn config_context<'a>(
    target: &TargetFile,
    id: &'a str,
    index: usize,
    before: bool,
) -> Option<backup_crypto::ConfigBackupContext<'a>> {
    let target = match target {
        TargetFile::CodexMcpConfig => backup_crypto::ConfigBackupTarget::CodexMcp,
        TargetFile::AntigravityMcpConfig => backup_crypto::ConfigBackupTarget::AntigravityMcp,
        _ => return None,
    };
    Some(backup_crypto::ConfigBackupContext {
        target,
        transaction: id,
        entry_index: index,
        side: if before {
            backup_crypto::ConfigBackupSide::Before
        } else {
            backup_crypto::ConfigBackupSide::After
        },
    })
}
