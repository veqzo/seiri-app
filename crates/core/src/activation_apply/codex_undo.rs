//! Drift-aware undo of a Codex profile as a new, root-bound transaction.
use super::{acknowledge, codex_state, ActivationError};
use crate::{
    backup_crypto::Vault,
    codex_toml,
    file_transactions::{
        CodexProfileRoots, FileChange, FileTransactions, TargetFile, TransactionRecord,
    },
    profile_store::unique_id,
};
use std::sync::Arc;
use zeroize::Zeroizing;

pub fn undo_codex_with_vault(
    roots: CodexProfileRoots,
    id: &str,
    acknowledged: bool,
    vault: Arc<dyn Vault>,
) -> Result<TransactionRecord, ActivationError> {
    acknowledge(acknowledged)?;
    let store = FileTransactions::open_codex_profile_with_keys(roots, vault)?;
    if store.has_pending()? {
        return Err(ActivationError::RecoveryRequired);
    }
    let state_bytes = store.read(&TargetFile::CodexState)?;
    let current = codex_state::parse(state_bytes.as_deref())?.ok_or(ActivationError::Conflict)?;
    if store.is_group_record(&current.transaction) || store.is_group_record(id) {
        return Err(ActivationError::GroupState);
    }
    if current
        .undo_transaction
        .as_deref()
        .unwrap_or(&current.transaction)
        != id
        || Some(current.codex_identity) != store.scope_identity()
        || Some(current.skill_root) != store.skill_root_binding()
        || store
            .committed_archive(&current.transaction)?
            .codex_state_after()?
            .as_ref()
            != state_bytes.as_ref()
    {
        return Err(ActivationError::Conflict);
    }
    let logical_bytes = store.committed_archive(id)?.codex_state_after()?;
    let logical = codex_state::parse(logical_bytes.as_deref())?.ok_or(ActivationError::Conflict)?;
    if current.profile != logical.profile
        || current.files != logical.files
        || (!current.mcp_released && !same_mcp(&store, current.mcp.as_ref(), logical.mcp.as_ref())?)
    {
        return Err(ActivationError::Conflict);
    }
    let source = store.codex_undo_source(id, current.mcp_released)?;
    let previous_bytes = source
        .iter()
        .find(|change| change.target == TargetFile::CodexState)
        .ok_or(ActivationError::Conflict)?
        .expected
        .as_deref();
    let mut previous = codex_state::parse(previous_bytes)?;
    let new_id = unique_id();
    let mut changes = Vec::with_capacity(source.len());
    for mut change in source {
        if change.target == TargetFile::CodexState {
            continue;
        }
        let mut live = Zeroizing::new(store.read(&change.target)?);
        let replacement =
            if change.target == TargetFile::CodexMcpConfig && *live != change.replacement {
                merge_mcp(
                    &store,
                    live.as_deref(),
                    current.mcp.as_ref(),
                    previous.as_mut(),
                    change.expected.is_none(),
                    &new_id,
                    changes.len(),
                )?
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
    if let Some(previous) = previous.as_mut() {
        if current.mcp_released {
            previous.mcp = None;
            previous.mcp_released = true;
        }
        if previous.undo_transaction.is_none() {
            previous.undo_transaction = Some(previous.transaction.clone());
        }
        previous.transaction = new_id.clone();
        previous.codex_identity = store.scope_identity().ok_or(ActivationError::Unavailable)?;
        previous.skill_root = store
            .skill_root_binding()
            .ok_or(ActivationError::Unavailable)?;
    }
    let replacement = previous
        .map(|state| serde_json::to_vec(&state).map_err(|_| ActivationError::Unavailable))
        .transpose()?;
    changes.push(FileChange {
        target: TargetFile::CodexState,
        expected: state_bytes,
        replacement,
    });
    store.apply_named(new_id, changes).map_err(Into::into)
}

fn same_mcp(
    store: &FileTransactions,
    current: Option<&codex_state::McpOwnership>,
    logical: Option<&codex_state::McpOwnership>,
) -> Result<bool, ActivationError> {
    match (current, logical) {
        (None, None) => Ok(true),
        (Some(a), Some(b)) if a.names == b.names && a.original_absent == b.original_absent => {
            let first = block(store, a)?;
            let second = block(store, b)?;
            let tables = |bytes: &[u8]| {
                bytes
                    .iter()
                    .position(|b| *b != b'\r' && *b != b'\n')
                    .unwrap_or(bytes.len())
            };
            Ok(first[tables(&first)..] == second[tables(&second)..])
        }
        _ => Ok(false),
    }
}

fn block(
    store: &FileTransactions,
    owned: &codex_state::McpOwnership,
) -> Result<Zeroizing<Vec<u8>>, ActivationError> {
    let side = Zeroizing::new(
        store
            .committed_archive(&owned.block.record)?
            .side(owned.block.index, false, &TargetFile::CodexMcpConfig)?
            .ok_or(ActivationError::Unavailable)?,
    );
    let end = owned
        .offset
        .checked_add(owned.length)
        .ok_or(ActivationError::Unavailable)?;
    Ok(Zeroizing::new(
        side.get(owned.offset..end)
            .ok_or(ActivationError::Unavailable)?
            .to_vec(),
    ))
}

fn merge_mcp(
    store: &FileTransactions,
    live: Option<&[u8]>,
    current: Option<&codex_state::McpOwnership>,
    previous: Option<&mut codex_state::State>,
    before_absent: bool,
    id: &str,
    index: usize,
) -> Result<Option<Vec<u8>>, ActivationError> {
    let live = live.unwrap_or(&[]);
    let current_block = current.map(|owned| block(store, owned)).transpose()?;
    let foreign = codex_toml::foreign(live, current_block.as_deref().map(Vec::as_slice))
        .map_err(|_| ActivationError::Conflict)?;
    let base = match current_block.as_deref() {
        Some(block) => {
            codex_toml::remove_block(live, block).map_err(|_| ActivationError::Conflict)?
        }
        None => Zeroizing::new(live.to_vec()),
    };
    let old = previous.and_then(|state| state.mcp.as_mut());
    let names: Vec<&str> = old.as_ref().map_or_else(Vec::new, |owned| {
        owned.names.iter().map(String::as_str).collect()
    });
    if !codex_toml::conflicts(&foreign, &names).is_empty() {
        return Err(ActivationError::Conflict);
    }
    let old_block = old.as_ref().map(|owned| block(store, owned)).transpose()?;
    let tables = old_block.as_deref().map_or(&[][..], |bytes| {
        let start = bytes
            .iter()
            .position(|byte| *byte != b'\r' && *byte != b'\n')
            .unwrap_or(bytes.len());
        &bytes[start..]
    });
    let mut result = codex_toml::append_block(&base, tables, foreign.line_ending)
        .map_err(|_| ActivationError::Conflict)?;
    codex_toml::check_result(&result.bytes, &foreign, &names)
        .map_err(|_| ActivationError::Conflict)?;
    if let Some(old) = old {
        old.block = super::Location {
            record: id.to_owned(),
            index,
        };
        old.offset = result.block.start;
        old.length = result.block.len();
    }
    if result.bytes.is_empty() && before_absent {
        Ok(None)
    } else {
        Ok(Some(std::mem::take(&mut *result.bytes)))
    }
}
