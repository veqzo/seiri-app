//! Planning the Seiri-owned Codex MCP block without parsing foreign values.
use super::{
    codex_state::McpOwnership, ActivationError, ActivationView, Archives, ChangeSummary, Location,
};
use crate::{
    backup_crypto::Vault,
    codex_toml,
    file_transactions::{FileChange, FileTransactions, TargetFile},
    mcp::McpLibrary,
};
use std::path::Path;
use zeroize::Zeroizing;

pub(super) struct Plan {
    pub change: Option<FileChange>,
    pub ownership: Option<McpOwnership>,
}

/// Builds one config change. Foreign bytes are only scanned and remain zeroized.
#[allow(clippy::too_many_arguments)]
pub(super) fn plan(
    store: &FileTransactions,
    archives: &mut Archives<'_>,
    seiri: &Path,
    vault: &dyn Vault,
    names: &[String],
    previous: Option<McpOwnership>,
    id: &str,
    index: usize,
    view: &mut ActivationView,
) -> Result<Plan, ActivationError> {
    if names.is_empty() && previous.is_none() {
        return Ok(Plan {
            change: None,
            ownership: None,
        });
    }
    let mut current = Zeroizing::new(store.read(&TargetFile::CodexMcpConfig)?);
    let live = current.as_deref().unwrap_or(&[]);
    let old = if let Some(owned) = &previous {
        let side = Zeroizing::new(
            archives
                .side(
                    &owned.block.record,
                    owned.block.index,
                    false,
                    &TargetFile::CodexMcpConfig,
                )?
                .ok_or(ActivationError::Unavailable)?,
        );
        let end = owned
            .offset
            .checked_add(owned.length)
            .ok_or(ActivationError::Unavailable)?;
        let block = side
            .get(owned.offset..end)
            .ok_or(ActivationError::Unavailable)?;
        Some(Zeroizing::new(block.to_vec()))
    } else {
        None
    };
    let foreign =
        codex_toml::foreign(live, old.as_deref().map(Vec::as_slice)).map_err(|error| {
            if let (Some(owned), Some(block)) = (&previous, old.as_deref()) {
                let missing =
                    !block.is_empty() && !live.windows(block.len()).any(|bytes| bytes == block);
                if error == codex_toml::TomlError::Drift && missing {
                    view.mcp_drift_release = true;
                    view.blockers.push(format!(
                        "The managed Codex MCP block changed: {}.",
                        owned.names.join(", ")
                    ));
                }
            }
            ActivationError::Conflict
        })?;
    let selected: Vec<&str> = names.iter().map(String::as_str).collect();
    let conflicts = codex_toml::conflicts(&foreign, &selected);
    if !conflicts.is_empty() {
        view.blockers.push(format!(
            "Codex MCP server names already exist: {}.",
            conflicts.join(", ")
        ));
        return Err(ActivationError::Conflict);
    }
    let base = match old.as_deref() {
        Some(block) => {
            codex_toml::remove_block(live, block).map_err(|_| ActivationError::Conflict)?
        }
        None => Zeroizing::new(live.to_vec()),
    };
    let servers = McpLibrary::new(seiri.to_owned())
        .resolve_codex_profile(names, vault)
        .map_err(|_| ActivationError::McpUnavailable)?;
    let tables = codex_toml::render_block(&servers, foreign.line_ending)
        .map_err(|_| ActivationError::McpFile)?;
    let mut appended = codex_toml::append_block(&base, &tables, foreign.line_ending)
        .map_err(|_| ActivationError::McpFile)?;
    codex_toml::check_result(&appended.bytes, &foreign, &selected)
        .map_err(|_| ActivationError::McpFile)?;
    let original_absent = previous
        .as_ref()
        .map_or(current.is_none(), |old| old.original_absent);
    let ownership = (!names.is_empty()).then(|| McpOwnership {
        block: Location {
            record: id.to_owned(),
            index,
        },
        offset: appended.block.start,
        length: appended.block.len(),
        names: names.to_vec(),
        original_absent,
    });
    let replacement = if appended.bytes.is_empty() && original_absent {
        None
    } else {
        Some(std::mem::take(&mut *appended.bytes))
    };
    if *current != replacement {
        view.changes.push(ChangeSummary {
            target: "Codex config.toml · mcp_servers".into(),
            action: if current.is_none() {
                "create"
            } else if replacement.is_none() {
                "remove"
            } else {
                "replace"
            },
        });
    }
    Ok(Plan {
        change: Some(FileChange {
            target: TargetFile::CodexMcpConfig,
            expected: current.take(),
            replacement,
        }),
        ownership,
    })
}
