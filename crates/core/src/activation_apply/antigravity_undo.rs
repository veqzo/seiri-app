//! Drift-aware undo of a Antigravity profile as a new, root-bound transaction.
use super::{acknowledge, antigravity_state, ActivationError};
use crate::{
    backup_crypto::Vault,
    file_transactions::{
        AntigravityRoots, FileChange, FileTransactions, TargetFile, TransactionRecord,
    },
    profile_store::unique_id,
};
use std::sync::Arc;
use zeroize::Zeroizing;

pub fn undo_antigravity_with_vault(
    roots: AntigravityRoots,
    id: &str,
    acknowledged: bool,
    vault: Arc<dyn Vault>,
) -> Result<TransactionRecord, ActivationError> {
    acknowledge(acknowledged)?;
    let store = FileTransactions::open_antigravity_with_keys(roots, vault)?;
    if store.has_pending()? {
        return Err(ActivationError::RecoveryRequired);
    }
    let state_bytes = store.read(&TargetFile::AntigravityState)?;
    let current =
        antigravity_state::parse(state_bytes.as_deref())?.ok_or(ActivationError::Conflict)?;
    if store.is_group_record(&current.transaction) || store.is_group_record(id) {
        return Err(ActivationError::GroupState);
    }
    if current
        .undo_transaction
        .as_deref()
        .unwrap_or(&current.transaction)
        != id
        || Some(current.antigravity_identity) != store.scope_identity()
        || store
            .committed_archive(&current.transaction)?
            .antigravity_state_after()?
            .as_ref()
            != state_bytes.as_ref()
    {
        return Err(ActivationError::Conflict);
    }
    let logical_bytes = store.committed_archive(id)?.antigravity_state_after()?;
    let logical =
        antigravity_state::parse(logical_bytes.as_deref())?.ok_or(ActivationError::Conflict)?;
    if current.profile != logical.profile
        || current.files != logical.files
        || (!current.mcp_released && current.mcp != logical.mcp)
    {
        return Err(ActivationError::Conflict);
    }
    store.bind_antigravity_skills(&current.skills)?;
    let source = store.antigravity_undo_source(id, current.mcp_released)?;
    let previous_bytes = source
        .iter()
        .find(|change| change.target == TargetFile::AntigravityState)
        .ok_or(ActivationError::Conflict)?
        .expected
        .as_deref();
    let mut previous = antigravity_state::parse(previous_bytes)?;
    if let Some(state) = &previous {
        store.bind_antigravity_skills(&state.skills)?;
    }
    let new_id = unique_id();
    let mut changes = Vec::with_capacity(source.len());
    for mut change in source {
        if change.target == TargetFile::AntigravityState {
            continue;
        }
        let mut live = Zeroizing::new(store.read(&change.target)?);
        let replacement =
            if change.target == TargetFile::AntigravityMcpConfig && *live != change.replacement {
                let now = live.as_deref().ok_or(ActivationError::Conflict)?;
                let mut merged = crate::mcp_overlay::revert(
                    change.expected.as_deref(),
                    change.replacement.as_deref(),
                    now,
                    crate::mcp_overlay::Scope::Global,
                )
                .ok_or(ActivationError::Conflict)?;
                Some(std::mem::take(&mut *merged))
            } else {
                if *live != change.replacement {
                    return Err(ActivationError::Conflict);
                }
                change.expected.take()
            };
        changes.push(FileChange {
            target: change.target.clone(),
            expected: live.take(),
            replacement,
        });
    }
    if previous.is_none() && !current.skills.is_empty() {
        previous = Some(antigravity_state::State {
            version: 1,
            directory_only: true,
            skills: current.skills.clone(),
            agent: antigravity_state::Agent::Antigravity,
            profile: current.profile.clone(),
            transaction: new_id.clone(),
            undo_transaction: None,
            mcp_released: current.mcp_released,
            antigravity_identity: current.antigravity_identity,
            files: Vec::new(),
            mcp: None,
        });
    }
    if let Some(previous) = previous.as_mut() {
        previous.skills.extend(current.skills.clone());
        if current.mcp_released {
            previous.mcp = None;
            previous.mcp_released = true;
        }
        if previous.undo_transaction.is_none() {
            previous.undo_transaction = Some(previous.transaction.clone());
        }
        previous.transaction = new_id.clone();
        previous.antigravity_identity =
            store.scope_identity().ok_or(ActivationError::Unavailable)?;
    }
    let replacement = previous
        .map(|state| serde_json::to_vec(&state).map_err(|_| ActivationError::Unavailable))
        .transpose()?;
    changes.push(FileChange {
        target: TargetFile::AntigravityState,
        expected: state_bytes,
        replacement,
    });
    store.apply_named(new_id, changes).map_err(Into::into)
}
