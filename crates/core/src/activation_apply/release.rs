//! Release of MCP ownership after a lost or unusable backup key (ADR 0026).
//! The release never reads, decrypts or changes `~/.claude.json`.
use super::{acknowledge, parse_state, ActivationError};
use crate::{
    backup_crypto::Vault,
    file_transactions::{self, FileChange, FileTransactions, TargetFile},
    mcp::NativeSecretStore,
    profile_store::unique_id,
};
use std::{path::Path, sync::Arc};

pub fn release_mcp(seiri: &Path, claude: &Path, acknowledged: bool) -> Result<(), ActivationError> {
    release_mcp_with_vault(seiri, claude, acknowledged, Arc::new(NativeSecretStore))
}

/// Rolls back a pending transaction without its `mcpConfig` entry, then writes the
/// active state without MCP ownership as a new backed-up transaction. The servers
/// that Seiri wrote stay in `~/.claude.json` as user entries.
pub fn release_mcp_with_vault(
    seiri: &Path,
    claude: &Path,
    acknowledged: bool,
    vault: Arc<dyn Vault>,
) -> Result<(), ActivationError> {
    acknowledge(acknowledged)?;
    let transactions = FileTransactions::open_with_keys(seiri, claude, vault)?;
    // Only for a key that cannot be read; a working key keeps the normal recovery.
    if !transactions.backup_key_unreadable()? {
        return Err(ActivationError::Conflict);
    }
    transactions.recover_without_mcp()?;
    let bytes = transactions.read(&TargetFile::ActivationState)?;
    let id = unique_id();
    let mut release = None;
    if let Some(mut state) = parse_state(bytes.as_deref())? {
        if state.mcp.take().is_some() {
            let old = transactions.committed_archive(&state.transaction)?;
            if old.state_after()? != bytes {
                return Err(ActivationError::Conflict);
            }
            // Each managed file keeps its bytes; the new record holds them as the
            // written side, so the next plan can still verify and undo the file.
            let mut changes = Vec::with_capacity(state.files.len() + 1);
            for file in &mut state.files {
                let written = old
                    .side(file.index, false, &file.target)?
                    .ok_or(ActivationError::Unavailable)?;
                file.index = changes.len();
                changes.push(FileChange {
                    target: file.target.clone(),
                    expected: Some(written.clone()),
                    replacement: Some(written),
                });
            }
            state.transaction = id.clone();
            let encoded = serde_json::to_vec(&state).map_err(|_| ActivationError::Unavailable)?;
            changes.push(FileChange {
                target: TargetFile::ActivationState,
                expected: bytes,
                replacement: Some(encoded),
            });
            file_transactions::validate_changes(&changes)?;
            release = Some(changes);
        }
    }
    transactions.release_mcp(id, release).map_err(Into::into)
}
