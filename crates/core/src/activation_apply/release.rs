//! Release of MCP ownership after a lost or unusable backup key (ADR 0026).
//! The release never reads, decrypts or changes `~/.claude.json`. It covers the global
//! state and every project state ([ADR 0027]).
use super::{acknowledge, parse_state, ActivationError};
use crate::{
    backup_crypto::Vault,
    file_transactions::{self, FileChange, FileTransactions, TargetFile},
    mcp::NativeSecretStore,
    profile_store::unique_id,
    project_store::ProjectStore,
};
use std::{path::Path, sync::Arc};

pub fn release_mcp(seiri: &Path, claude: &Path, acknowledged: bool) -> Result<(), ActivationError> {
    release_mcp_with_vault(seiri, claude, acknowledged, Arc::new(NativeSecretStore))
}

/// Rolls back a pending transaction without its `mcpConfig` entry, then writes each
/// active state (global, then every project) without MCP ownership as a new backed-up
/// transaction. The key marker goes last, so an interrupted release is finished by
/// running it again. The servers that Seiri wrote stay in `~/.claude.json` as user entries.
pub fn release_mcp_with_vault(
    seiri: &Path,
    claude: &Path,
    acknowledged: bool,
    vault: Arc<dyn Vault>,
) -> Result<(), ActivationError> {
    acknowledge(acknowledged)?;
    let transactions = FileTransactions::open_with_keys(seiri, claude, vault.clone())?;
    // Only for a key that cannot be read; a working key keeps the normal recovery.
    if !transactions.backup_key_unreadable()? {
        return Err(ActivationError::Conflict);
    }
    let home = claude.parent().ok_or(ActivationError::Unavailable)?;
    let projects = ProjectStore::new(seiri.to_owned(), home.to_owned());
    match transactions.pending_project()? {
        Some(id) => project_transactions(&projects, seiri, claude, &id, &vault)
            .map_err(|_| ActivationError::RecoveryRequired)?
            .recover_without_mcp()
            .map(|_| ())?,
        None => transactions.recover_without_mcp().map(|_| ())?,
    }
    release_scope(&transactions)?;
    for id in projects
        .ids_with_state()
        .map_err(|_| ActivationError::ProjectUnavailable)?
    {
        // The state is read without the folder; only MCP ownership needs it open.
        let state = FileTransactions::project_state(seiri, claude, &id)?;
        if parse_state(state.as_deref())?.is_some_and(|state| state.mcp.is_some()) {
            release_scope(&project_transactions(
                &projects, seiri, claude, &id, &vault,
            )?)?;
        }
    }
    transactions.release_mcp_marker().map_err(Into::into)
}

fn project_transactions(
    projects: &ProjectStore,
    seiri: &Path,
    claude: &Path,
    id: &str,
    vault: &Arc<dyn Vault>,
) -> Result<FileTransactions, ActivationError> {
    let scope = projects
        .activation_scope(id)
        .map_err(|_| ActivationError::ProjectUnavailable)?;
    FileTransactions::open_project_with_keys(seiri, claude, scope, vault.clone())
        .map_err(|_| ActivationError::ProjectUnavailable)
}

/// Commits the state of one scope without MCP ownership. A scope without MCP ownership
/// stays as it is.
fn release_scope(transactions: &FileTransactions) -> Result<(), ActivationError> {
    let bytes = transactions.read(&TargetFile::ActivationState)?;
    let Some(mut state) = parse_state(bytes.as_deref())? else {
        return Ok(());
    };
    if state.mcp.take().is_none() {
        return Ok(());
    }
    let old = transactions.committed_archive(&state.transaction)?;
    if old.state_after()? != bytes {
        return Err(ActivationError::Conflict);
    }
    // Each managed file keeps its bytes; the new record holds them as the
    // written side, so the next plan can still verify and undo the file.
    let id = unique_id();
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
    transactions
        .release_mcp_record(id, changes)
        .map_err(Into::into)
}
