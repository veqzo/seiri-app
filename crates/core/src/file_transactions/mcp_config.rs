//! The `mcpConfig` target: `~/.claude.json` reads, writes, encrypted backup sides and
//! server-level undo (ADR 0026).
use super::{
    atomic_file, unavailable, FileChange, FileTransactions, TargetFile, TransactionArchive,
    TransactionError,
};
use crate::{backup_crypto, mcp_overlay, safe_fs};
use std::{borrow::Cow, io};
use zeroize::Zeroizing;

const NAME: &str = ".claude.json";

impl FileTransactions {
    pub(super) fn backup_key(&self, create: bool) -> Result<Zeroizing<[u8; 32]>, TransactionError> {
        let keys = self.keys.as_ref().ok_or(TransactionError::Keyring)?;
        keys.backup_key(create)
            .map_err(|_| TransactionError::Keyring)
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

    pub(super) fn write_mcp(&self, bytes: Option<&[u8]>) -> Result<(), TransactionError> {
        let home = self.home()?;
        match bytes {
            Some(bytes) => atomic_file(home, NAME, bytes, false),
            None => match home.remove_file(NAME) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(unavailable(error)),
            },
        }
    }

    /// Turns a byte-level undo into a server-level undo when the file changed since
    /// the transaction. `change.expected` is the after side, `replacement` the before side.
    pub(super) fn merge_undo(&self, change: &mut FileChange) -> Result<(), TransactionError> {
        let mut current = Zeroizing::new(self.read_mcp()?);
        if *current == change.expected {
            return Ok(());
        }
        let now = current.as_deref().ok_or(TransactionError::Conflict)?;
        let mut merged = mcp_overlay::revert(
            change.replacement.as_deref(),
            change.expected.as_deref(),
            now,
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
        let mut plain = backup_crypto::open(key, &self.id, index, before, sealed)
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
    if *target != TargetFile::McpConfig {
        return Ok(Cow::Borrowed(bytes));
    }
    let key = key.ok_or(TransactionError::Keyring)?;
    let mut sealed = backup_crypto::seal(key, id, index, before, bytes)
        .map_err(|_| TransactionError::Unavailable)?;
    Ok(Cow::Owned(std::mem::take(&mut *sealed)))
}
