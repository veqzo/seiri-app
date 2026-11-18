//! Validated, secret-free ownership metadata for the Antigravity scope ([ADR 0036]).
//! The state names no value: servers are located in encrypted backup sides.
use super::{codex_state::ManagedFile, mcp::McpOwnership, ActivationError, Location};
use crate::{
    backup_crypto::Vault,
    codex_toml,
    file_transactions::{self, AntigravityRoots, FileChange, FileTransactions, TargetFile},
    profile_store::{unique_id, validate_name},
    safe_fs,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path, sync::Arc};

const STATE_FILE: &str = "antigravity-activation-state.json";

/// Recovers a pending Antigravity transaction only under its original roots.
pub fn recover_antigravity_with_vault(
    roots: AntigravityRoots,
    acknowledged: bool,
    vault: Arc<dyn Vault>,
) -> Result<(), ActivationError> {
    super::acknowledge(acknowledged)?;
    FileTransactions::open_antigravity_with_keys(roots, vault)?
        .recover()
        .map(|_| ())
        .map_err(Into::into)
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct State {
    pub version: u8,
    #[serde(default)]
    pub directory_only: bool,
    #[serde(default)]
    pub skills: BTreeMap<String, (u64, u64)>,
    pub agent: Agent,
    pub profile: String,
    pub transaction: String,
    #[serde(default)]
    pub undo_transaction: Option<String>,
    #[serde(default)]
    pub mcp_released: bool,
    pub antigravity_identity: (u64, u64),
    pub files: Vec<ManagedFile>,
    pub mcp: Option<McpOwnership>,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(super) enum Agent {
    Antigravity,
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
                || state.skills.len() > 512
                || state.skills.keys().any(|name| validate_name(name).is_err())
                || (state.directory_only && (!state.files.is_empty() || state.mcp.is_some()))
                || state.files.len() > 4095
                || (state.mcp_released && state.mcp.is_some())
            {
                return Err(ActivationError::Unavailable);
            }
            let mut changes = Vec::with_capacity(state.files.len());
            for file in &state.files {
                if !matches!(
                    file.target,
                    TargetFile::AntigravityInstructions | TargetFile::AntigravitySkill { .. }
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
            if let Some(mcp) = &state.mcp {
                if !mcp.valid() || !mcp.names().all(codex_toml::valid_name) {
                    return Err(ActivationError::Unavailable);
                }
            }
            Ok(state)
        })
        .transpose()
}

pub(crate) fn validate(bytes: &[u8]) -> Result<(), ActivationError> {
    parse(Some(bytes)).map(|_| ())
}

fn valid_location(location: &Location) -> bool {
    file_transactions::valid_id(&location.record) && location.index < 4096
}

/// The state file of the Seiri root, read without opening any agent root.
fn read_state(seiri: &Path) -> Result<Option<Vec<u8>>, ActivationError> {
    let root = safe_fs::open_root(seiri).map_err(|_| ActivationError::Unavailable)?;
    match safe_fs::read(&root, Path::new(STATE_FILE), 2 * 1024 * 1024) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(ActivationError::Unavailable),
    }
}

/// The committed record of the state must be the record that holds the live bytes.
fn matches_record(
    store: &FileTransactions,
    state: &State,
    bytes: &[u8],
) -> Result<(), ActivationError> {
    if store
        .committed_or_participant(&state.transaction)?
        .antigravity_state_after()?
        .as_deref()
        != Some(bytes)
    {
        return Err(ActivationError::Conflict);
    }
    Ok(())
}

/// Drops only Antigravity MCP ownership. It opens neither the config home nor
/// `mcp_config.json`; the servers that Seiri wrote stay as user entries.
pub(super) fn release_state(
    seiri: &Path,
    claude: &Path,
    vault: Arc<dyn Vault>,
) -> Result<(), ActivationError> {
    let Some(bytes) = read_state(seiri)? else {
        return Ok(());
    };
    let mut state = parse(Some(&bytes))?.ok_or(ActivationError::Unavailable)?;
    let store = FileTransactions::open_detached_antigravity_state(
        seiri,
        claude,
        state.antigravity_identity,
        vault,
    )?;
    let group = store.is_group_record(&state.transaction);
    if state.mcp.is_none() && !group {
        return Ok(());
    }
    matches_record(&store, &state, &bytes)?;
    // A group record is non-undoable once its release ran, with or without MCP
    // ownership (ADR 0037). Its skill ownership stays with the state.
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
            target: TargetFile::AntigravityState,
            expected: Some(bytes),
            replacement: Some(replacement),
        }],
    )?;
    Ok(())
}

/// Checks the final state while the caller holds the shared transaction lock. A state
/// that still owns MCP servers, or that no committed record backs, blocks the release.
pub(super) fn verify_released(
    seiri: &Path,
    claude: &Path,
    vault: Arc<dyn Vault>,
) -> Result<(), ActivationError> {
    let Some(bytes) = read_state(seiri)? else {
        return Ok(());
    };
    let state = parse(Some(&bytes))?.ok_or(ActivationError::Unavailable)?;
    if state.mcp.is_some() {
        return Err(ActivationError::RecoveryRequired);
    }
    let store = FileTransactions::open_detached_antigravity_state(
        seiri,
        claude,
        state.antigravity_identity,
        vault,
    )?;
    matches_record(&store, &state, &bytes)
}

/// Identity of the Antigravity state in the Seiri root, if one exists.
pub(super) fn state_identity(seiri: &Path) -> Result<Option<(u64, u64)>, ActivationError> {
    Ok(parse(read_state(seiri)?.as_deref())?.map(|state| state.antigravity_identity))
}
