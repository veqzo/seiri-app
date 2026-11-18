//! Release of MCP ownership after a lost or unusable backup key (ADR 0026).
//! The release never reads, decrypts or changes `~/.claude.json`. It covers the global
//! state and every project state ([ADR 0027]).
use super::{
    acknowledge,
    group::{release_group_pending_with_vault, GroupRoots},
    parse_state, ActivationError,
};
use crate::{
    backup_crypto::Vault,
    file_transactions::{
        self, AntigravityRoots, CodexProfileRoots, FileChange, FileTransactions, TargetFile,
        TransactionError,
    },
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
    // The legacy release cannot release a group: it fails closed on a group pointer
    // and on a state that a group record backs (ADR 0037).
    refuse_group(&transactions)?;
    transactions.refuse_antigravity_state()?;
    // The legacy release does not know how to clear Codex ownership.
    transactions.refuse_codex_state()?;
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
    release_claude_scopes(&transactions, &projects, seiri, claude, &vault)?;
    transactions.release_mcp_marker().map_err(Into::into)
}

/// Release all managed scopes after a lost key. Agent roots are trusted native inputs.
/// An Antigravity pending record is released first and never opens its live config.
#[allow(clippy::too_many_arguments)]
pub fn release_mcp_coordinated_with_vault(
    seiri: &Path,
    claude: &Path,
    codex: &Path,
    agents: &Path,
    antigravity: &Path,
    home: &Path,
    acknowledged: bool,
    vault: Arc<dyn Vault>,
) -> Result<(), ActivationError> {
    acknowledge(acknowledged)?;
    let transactions = FileTransactions::open_with_keys(seiri, claude, vault.clone())?;
    super::antigravity_state::state_identity(seiri)?;
    if !transactions.backup_key_unreadable()? {
        return Err(ActivationError::Conflict);
    }
    let projects = ProjectStore::new(
        seiri.to_owned(),
        claude
            .parent()
            .ok_or(ActivationError::Unavailable)?
            .to_owned(),
    );
    if transactions.pending_group()?.is_some() {
        let roots = GroupRoots::capture(seiri, claude, codex, agents, antigravity, home)?;
        release_group_pending_with_vault(seiri, roots, vault.clone())?;
    } else if transactions.has_antigravity_pending()? {
        let identity = transactions
            .pending_antigravity_identity()?
            .ok_or(ActivationError::RecoveryRequired)?;
        let detached = FileTransactions::open_detached_antigravity_state(
            seiri,
            claude,
            identity,
            vault.clone(),
        )?;
        if detached.pending_antigravity_state_only()? {
            detached.recover()?;
        } else {
            let roots = AntigravityRoots::capture(seiri, antigravity, claude, codex, agents, home)?;
            FileTransactions::open_antigravity_with_keys(roots, vault.clone())?
                .release_antigravity_pending(true)?;
        }
    } else if let Some((identity, binding)) = transactions.pending_codex_metadata()? {
        if let Some(binding) = binding {
            let detached = FileTransactions::open_detached_codex_state(
                seiri,
                claude,
                identity,
                binding,
                vault.clone(),
            )?;
            if detached.pending_is_state_only()? {
                detached.recover()?;
            } else {
                let roots = CodexProfileRoots::capture(seiri, codex, agents, claude, home)?;
                FileTransactions::open_codex_profile_with_keys(roots, vault.clone())?
                    .release_codex_pending_coordinated(true)?;
            }
        } else {
            FileTransactions::open_codex_with_keys(seiri, codex, vault.clone())?
                .release_codex_pending_coordinated(true)?;
        }
    } else {
        match transactions.pending_project()? {
            Some(id) => project_transactions(&projects, seiri, claude, &id, &vault)
                .map_err(|_| ActivationError::RecoveryRequired)?
                .recover_without_mcp()
                .map(|_| ())?,
            None => transactions.recover_without_mcp().map(|_| ())?,
        }
    }
    release_claude_scopes(&transactions, &projects, seiri, claude, &vault)?;
    super::codex_state::release_state(seiri, claude, vault.clone())?;
    super::antigravity_state::release_state(seiri, claude, vault.clone())?;
    transactions
        .release_mcp_marker_checked(|| {
            super::codex_state::verify_released(seiri, claude, vault.clone())
                .map_err(|_| TransactionError::RecoveryRequired)?;
            super::antigravity_state::verify_released(seiri, claude, vault)
                .map_err(|_| TransactionError::RecoveryRequired)
        })
        .map_err(Into::into)
}

/// The legacy release does not know groups: any group pointer, or a global state that a
/// group record backs, blocks it.
fn refuse_group(transactions: &FileTransactions) -> Result<(), ActivationError> {
    if transactions.pending_group()?.is_some() {
        return Err(ActivationError::RecoveryRequired);
    }
    let bytes = transactions.read(&TargetFile::ActivationState)?;
    if parse_state(bytes.as_deref())?
        .is_some_and(|state| transactions.is_group_record(&state.transaction))
    {
        return Err(ActivationError::RecoveryRequired);
    }
    Ok(())
}

fn release_claude_scopes(
    transactions: &FileTransactions,
    projects: &ProjectStore,
    seiri: &Path,
    claude: &Path,
    vault: &Arc<dyn Vault>,
) -> Result<(), ActivationError> {
    release_scope(transactions)?;
    for id in projects
        .ids_with_state()
        .map_err(|_| ActivationError::ProjectUnavailable)?
    {
        // The state is read without the folder; only MCP ownership needs it open.
        let state = FileTransactions::project_state(seiri, claude, &id)?;
        if parse_state(state.as_deref())?.is_some_and(|state| state.mcp.is_some()) {
            release_scope(&project_transactions(projects, seiri, claude, &id, vault)?)?;
        }
    }
    Ok(())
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
    let group = transactions.is_group_record(&state.transaction);
    if state.mcp.is_none() && !group {
        return Ok(());
    }
    let old = transactions.committed_or_participant(&state.transaction)?;
    if old.state_after()? != bytes {
        return Err(ActivationError::Conflict);
    }
    // A group record is non-undoable once its release ran, with or without MCP
    // ownership (ADR 0037). Marking again changes nothing.
    if group {
        transactions.mark_group_released(&state.transaction)?;
    }
    if state.mcp.take().is_none() {
        return Ok(());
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
