//! Validated, secret-free ownership metadata for the Codex profile scope.
use super::{ActivationError, Location};
use crate::{
    backup_crypto::Vault,
    file_transactions::{CodexProfileRoots, FileTransactions},
    profile_store::unique_id,
    safe_fs,
};
use crate::{
    codex_toml,
    file_transactions::{self, FileChange, SkillRootBinding, TargetFile},
    profile_store::validate_name,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::{path::Path, sync::Arc};

/// Recovers a pending Codex profile transaction only under its original roots.
pub fn recover_codex_with_vault(
    roots: CodexProfileRoots,
    acknowledged: bool,
    vault: Arc<dyn Vault>,
) -> Result<(), ActivationError> {
    super::acknowledge(acknowledged)?;
    FileTransactions::open_codex_profile_with_keys(roots, vault)?
        .recover_legacy()
        .map(|_| ())
        .map_err(Into::into)
}

/// Relinquish a drifted MCP block without reading or changing the Codex config.
pub fn release_codex_mcp_with_vault(
    roots: CodexProfileRoots,
    acknowledged: bool,
    vault: Arc<dyn Vault>,
) -> Result<(), ActivationError> {
    super::acknowledge(acknowledged)?;
    let store = FileTransactions::open_codex_profile_with_keys(roots, vault)?;
    if store.has_pending()? {
        return Err(ActivationError::RecoveryRequired);
    }
    let bytes = store.read(&TargetFile::CodexState)?;
    let mut state = parse(bytes.as_deref())?.ok_or(ActivationError::Conflict)?;
    // The drift release of a single scope cannot clear the ownership of a group record.
    if store.is_group_record(&state.transaction) {
        return Err(ActivationError::RecoveryRequired);
    }
    if Some(state.codex_identity) != store.scope_identity()
        || Some(state.skill_root) != store.skill_root_binding()
        || store
            .committed_archive(&state.transaction)?
            .codex_state_after()?
            .as_ref()
            != bytes.as_ref()
    {
        return Err(ActivationError::Conflict);
    }
    if state.mcp.is_none() {
        return Ok(());
    }
    state.mcp = None;
    state.mcp_released = true;
    let id = unique_id();
    if state.undo_transaction.is_none() {
        state.undo_transaction = Some(state.transaction.clone());
    }
    state.transaction = id.clone();
    let replacement = serde_json::to_vec(&state).map_err(|_| ActivationError::Unavailable)?;
    store.release_codex_ownership_record(
        id,
        FileChange {
            target: TargetFile::CodexState,
            expected: bytes,
            replacement: Some(replacement),
        },
    )?;
    Ok(())
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct State {
    pub version: u8,
    pub agent: Agent,
    pub profile: String,
    pub transaction: String,
    #[serde(default)]
    pub undo_transaction: Option<String>,
    #[serde(default)]
    pub mcp_released: bool,
    pub codex_identity: (u64, u64),
    pub skill_root: SkillRootBinding,
    pub files: Vec<ManagedFile>,
    #[serde(deserialize_with = "deserialize_mcp")]
    pub mcp: Option<McpOwnership>,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(super) enum Agent {
    Codex,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct ManagedFile {
    pub target: TargetFile,
    pub baseline: Location,
    pub current: Location,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct McpOwnership {
    pub block: Location,
    pub offset: usize,
    pub length: usize,
    pub names: Vec<String>,
    pub original_absent: bool,
}

pub(super) fn parse(bytes: Option<&[u8]>) -> Result<Option<State>, ActivationError> {
    bytes
        .map(|bytes| {
            let state: State =
                serde_json::from_slice(bytes).map_err(|_| ActivationError::Unavailable)?;
            if state.version != 1
                || validate_name(&state.profile).is_err()
                || !file_transactions::valid_id(&state.transaction)
                || state
                    .undo_transaction
                    .as_deref()
                    .is_some_and(|id| !file_transactions::valid_id(id))
                || state.files.len() > 4095
            {
                return Err(ActivationError::Unavailable);
            }
            let mut changes = Vec::with_capacity(state.files.len());
            for file in &state.files {
                if !matches!(
                    file.target,
                    TargetFile::CodexInstructions
                        | TargetFile::CodexSkill { .. }
                        | TargetFile::CodexSkillLink { .. }
                ) || !valid_location(&file.baseline)
                    || !valid_location(&file.current)
                {
                    return Err(ActivationError::Unavailable);
                }
                changes.push(FileChange {
                    target: file.target.clone(),
                    expected: None,
                    replacement: None,
                });
            }
            file_transactions::validate_changes(&changes)?;
            if state.mcp_released && state.mcp.is_some() {
                return Err(ActivationError::Unavailable);
            }
            if let Some(mcp) = &state.mcp {
                let mut names = BTreeSet::new();
                if !valid_location(&mcp.block)
                    || mcp.length == 0
                    || mcp
                        .offset
                        .checked_add(mcp.length)
                        .is_none_or(|end| end > 1024 * 1024)
                    || mcp.names.is_empty()
                    || mcp.names.len() > 128
                    || mcp
                        .names
                        .iter()
                        .any(|name| !codex_toml::valid_name(name) || !names.insert(name))
                {
                    return Err(ActivationError::Unavailable);
                }
            }
            Ok(state)
        })
        .transpose()
}

fn valid_location(location: &Location) -> bool {
    file_transactions::valid_id(&location.record) && location.index < 4096
}

fn deserialize_mcp<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<McpOwnership>, D::Error> {
    Option::deserialize(deserializer)
}

/// Drops only Codex MCP ownership, without opening either agent root.
pub(super) fn release_state(
    seiri: &Path,
    claude: &Path,
    vault: Arc<dyn Vault>,
) -> Result<(), ActivationError> {
    let root = safe_fs::open_root(seiri).map_err(|_| ActivationError::Unavailable)?;
    let bytes = match safe_fs::read(
        &root,
        Path::new("codex-activation-state.json"),
        2 * 1024 * 1024,
    ) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(ActivationError::Unavailable),
    };
    let mut state = parse(Some(&bytes))?.ok_or(ActivationError::Unavailable)?;
    let store = FileTransactions::open_detached_codex_state(
        seiri,
        claude,
        state.codex_identity,
        state.skill_root,
        vault,
    )?;
    let group = store.is_group_record(&state.transaction);
    if state.mcp.is_none() && !group {
        return Ok(());
    }
    if store
        .committed_or_participant(&state.transaction)?
        .codex_state_after()?
        .as_deref()
        != Some(bytes.as_slice())
    {
        return Err(ActivationError::Conflict);
    }
    // A group record is non-undoable once its release ran, with or without MCP
    // ownership (ADR 0037). Marking again changes nothing.
    if group {
        store.mark_group_released(&state.transaction)?;
    }
    if state.mcp.is_none() {
        return Ok(());
    }
    state.mcp = None;
    state.mcp_released = true;
    let id = unique_id();
    if state.undo_transaction.is_none() {
        state.undo_transaction = Some(state.transaction.clone());
    }
    state.transaction = id.clone();
    let replacement = serde_json::to_vec(&state).map_err(|_| ActivationError::Unavailable)?;
    store.release_mcp_record(
        id,
        vec![FileChange {
            target: TargetFile::CodexState,
            expected: Some(bytes),
            replacement: Some(replacement),
        }],
    )?;
    Ok(())
}

/// Check the final state while the caller holds the shared transaction lock.
pub(super) fn verify_released(
    seiri: &Path,
    claude: &Path,
    vault: Arc<dyn Vault>,
) -> Result<(), ActivationError> {
    let root = safe_fs::open_root(seiri).map_err(|_| ActivationError::Unavailable)?;
    let bytes = match safe_fs::read(
        &root,
        Path::new("codex-activation-state.json"),
        2 * 1024 * 1024,
    ) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(ActivationError::Unavailable),
    };
    let state = parse(Some(&bytes))?.ok_or(ActivationError::Unavailable)?;
    if state.mcp.is_some() {
        return Err(ActivationError::RecoveryRequired);
    }
    let store = FileTransactions::open_detached_codex_state(
        seiri,
        claude,
        state.codex_identity,
        state.skill_root,
        vault,
    )?;
    if store
        .committed_or_participant(&state.transaction)?
        .codex_state_after()?
        .as_deref()
        != Some(bytes.as_slice())
    {
        return Err(ActivationError::Conflict);
    }
    Ok(())
}
