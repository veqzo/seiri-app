//! Read access to a stored transaction record.
use super::*;

pub(crate) struct TransactionArchive {
    pub(super) id: String,
    pub(super) record: Dir,
    pub(super) manifest: Manifest,
    pub(crate) manifest_bytes: usize,
    pub(super) keys: Option<Arc<dyn Vault>>,
    pub(super) state_only: bool,
    /// Fetched from the keyring at the first encrypted side.
    pub(super) key: std::cell::OnceCell<Zeroizing<[u8; 32]>>,
}
impl TransactionArchive {
    pub(crate) fn side(
        &self,
        index: usize,
        before: bool,
        target: &TargetFile,
    ) -> Result<Option<Vec<u8>>, TransactionError> {
        if self.state_only
            && !matches!(
                target,
                TargetFile::CodexState | TargetFile::AntigravityState
            )
        {
            return Err(TransactionError::Invalid);
        }
        let entry = self
            .manifest
            .entries
            .get(index)
            .ok_or(TransactionError::Invalid)?;
        if &entry.target != target {
            return Err(TransactionError::Invalid);
        }
        let length = if before { entry.before } else { entry.after };
        let sealed = target.encrypted();
        length
            .map(|length| {
                let dir = child(&self.record, if before { "before" } else { "after" }, false)?;
                let stored = length + if sealed { OVERHEAD } else { 0 };
                let bytes = safe_fs::read(&dir, Path::new(&format!("{index}.bin")), stored)
                    .map_err(unavailable)?;
                if bytes.len() != stored {
                    return Err(TransactionError::Invalid);
                }
                if sealed {
                    let plain = self.open_side(index, before, target, &bytes)?;
                    if plain.len() != length {
                        return Err(TransactionError::Invalid);
                    }
                    return Ok(plain);
                }
                Ok(bytes)
            })
            .transpose()
    }
    pub(crate) fn state_after(&self) -> Result<Option<Vec<u8>>, TransactionError> {
        let index = self
            .manifest
            .entries
            .iter()
            .position(|entry| entry.target == TargetFile::ActivationState)
            .ok_or(TransactionError::Invalid)?;
        self.side(index, false, &TargetFile::ActivationState)
    }

    pub(crate) fn antigravity_state_after(&self) -> Result<Option<Vec<u8>>, TransactionError> {
        let index = self
            .manifest
            .entries
            .iter()
            .position(|entry| entry.target == TargetFile::AntigravityState)
            .ok_or(TransactionError::Invalid)?;
        self.side(index, false, &TargetFile::AntigravityState)
    }

    pub(crate) fn codex_state_after(&self) -> Result<Option<Vec<u8>>, TransactionError> {
        let index = self
            .manifest
            .entries
            .iter()
            .position(|entry| entry.target == TargetFile::CodexState)
            .ok_or(TransactionError::Invalid)?;
        self.side(index, false, &TargetFile::CodexState)
    }
}
