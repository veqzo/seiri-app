//! MCP on/off for a global Claude profile ([ADR 0026]). Seiri owns single servers in
//! `~/.claude.json`; their values live only in encrypted backup sides.
use super::{charge, ActivationError, ActivationView, Archives, ChangeSummary, Location};
use crate::{
    backup_crypto::Vault,
    file_transactions::{FileChange, FileTransactions, TargetFile, TransactionError},
    mcp::McpLibrary,
    mcp_overlay::{self, Baseline, Bytes, Owned},
    profile_store::validate_name,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use zeroize::Zeroizing;

const MAX_SERVERS: usize = 512;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct McpOwnership {
    /// `~/.claude.json` did not exist before Seiri wrote the first server.
    created_file: bool,
    /// `mcpServers` did not exist before Seiri wrote the first server.
    created_key: bool,
    servers: Vec<OwnedServer>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnedServer {
    name: String,
    /// The `mcpConfig` after side that holds the value Seiri wrote.
    written: Location,
    /// The `mcpConfig` before side that holds the original value; `None` if absent.
    baseline: Option<Location>,
}
impl McpOwnership {
    pub(super) fn valid(&self) -> bool {
        let mut seen = BTreeSet::new();
        let location = |location: &Location| {
            location.index < 4096 && crate::file_transactions::valid_id(&location.record)
        };
        !self.servers.is_empty()
            && self.servers.len() <= MAX_SERVERS
            && self.servers.iter().all(|server| {
                validate_name(&server.name).is_ok()
                    && seen.insert(server.name.as_str())
                    && location(&server.written)
                    && server.baseline.as_ref().is_none_or(location)
            })
    }
}

/// The planned `mcpConfig` change and the resolved values for the apply recheck.
pub(super) struct McpPlan {
    pub ownership: Option<McpOwnership>,
    pub resolved: BTreeMap<String, Bytes>,
}

pub(super) fn resolve(
    seiri: &Path,
    names: &[String],
    vault: &dyn Vault,
) -> Result<BTreeMap<String, Bytes>, ActivationError> {
    if names.len() > MAX_SERVERS {
        return Err(ActivationError::Limit);
    }
    let library = McpLibrary::new(seiri.to_owned());
    names
        .iter()
        .map(|name| {
            let value = library
                .resolve_claude(name, vault)
                .map_err(|_| ActivationError::McpUnavailable)?;
            Ok((name.clone(), value))
        })
        .collect()
}

/// Adds the `mcpConfig` change when the profile or the old state has servers. The change
/// joins also without new bytes, so every location points to an existing side.
#[allow(clippy::too_many_arguments)]
pub(super) fn plan(
    transactions: &FileTransactions,
    vault: &dyn Vault,
    seiri: &Path,
    names: &[String],
    owned: Option<McpOwnership>,
    archives: &mut Archives<'_>,
    id: &str,
    view: &mut ActivationView,
    changes: &mut Vec<FileChange>,
) -> Result<McpPlan, ActivationError> {
    if names.is_empty() && owned.is_none() {
        return Ok(McpPlan {
            ownership: None,
            resolved: BTreeMap::new(),
        });
    }
    let resolved = resolve(seiri, names, vault)?;
    let current =
        Zeroizing::new(
            transactions
                .read(&TargetFile::McpConfig)
                .map_err(|error| match error {
                    TransactionError::RecoveryRequired => ActivationError::RecoveryRequired,
                    TransactionError::Unavailable => ActivationError::Unavailable,
                    _ => ActivationError::McpFile,
                })?,
        );
    charge(archives.reads, current.as_ref().map_or(0, Vec::len))?;
    let index = changes.len();
    let (servers, created) = match owned {
        Some(owned) => (owned.servers, Some((owned.created_file, owned.created_key))),
        None => (Vec::new(), None),
    };
    // Each side is decrypted once, even when many servers point to it.
    let mut sides: BTreeMap<(String, usize, bool), Bytes> = BTreeMap::new();
    let mut values = Vec::with_capacity(servers.len());
    for server in &servers {
        let written = value(archives, &mut sides, &server.written, false, &server.name)?;
        let baseline = server
            .baseline
            .as_ref()
            .map(|location| value(archives, &mut sides, location, true, &server.name))
            .transpose()?;
        values.push((written, baseline));
    }
    let owned: Vec<Owned<'_>> = servers
        .iter()
        .zip(&values)
        .map(|(server, (written, baseline))| Owned {
            name: &server.name,
            written,
            baseline: baseline.as_deref().map(|baseline| &baseline[..]),
        })
        .collect();
    let mut outcome = mcp_overlay::plan(current.as_deref(), &resolved, &owned, created)
        .map_err(|_| ActivationError::McpFile)?;
    let old: BTreeMap<&str, &OwnedServer> = servers
        .iter()
        .map(|server| (server.name.as_str(), server))
        .collect();
    let here = || Location {
        record: id.to_owned(),
        index,
    };
    let mut next = Vec::with_capacity(outcome.servers.len());
    for (name, baseline) in &outcome.servers {
        let baseline = match baseline {
            Baseline::Keep => old
                .get(name.as_str())
                .ok_or(ActivationError::Unavailable)?
                .baseline
                .as_ref()
                .map(|location| Location {
                    record: location.record.clone(),
                    index: location.index,
                }),
            Baseline::Current => Some(here()),
            Baseline::Absent => None,
        };
        next.push(OwnedServer {
            name: name.clone(),
            written: here(),
            baseline,
        });
    }
    view.mcp = std::mem::take(&mut outcome.rows);
    let replacement = outcome
        .bytes
        .take()
        .map(|mut bytes| std::mem::take(&mut *bytes));
    if replacement != *current {
        view.changes.push(ChangeSummary {
            target: "~/.claude.json · mcpServers".into(),
            action: match (current.as_ref(), &replacement) {
                (None, _) => "create",
                (_, None) => "remove",
                _ => "replace",
            },
        });
    }
    let mut current = current;
    changes.push(FileChange {
        target: TargetFile::McpConfig,
        expected: current.take(),
        replacement,
    });
    let ownership = (!next.is_empty()).then_some(McpOwnership {
        created_file: outcome.created_file,
        created_key: outcome.created_key,
        servers: next,
    });
    Ok(McpPlan {
        ownership,
        resolved,
    })
}

/// The member `name` of one archived `mcpConfig` side.
fn value(
    archives: &mut Archives<'_>,
    sides: &mut BTreeMap<(String, usize, bool), Bytes>,
    location: &Location,
    before: bool,
    name: &str,
) -> Result<Bytes, ActivationError> {
    let key = (location.record.clone(), location.index, before);
    if !sides.contains_key(&key) {
        let mut side = archives
            .side(
                &location.record,
                location.index,
                before,
                &TargetFile::McpConfig,
            )?
            .ok_or(ActivationError::Unavailable)?;
        sides.insert(key.clone(), Zeroizing::new(std::mem::take(&mut side)));
    }
    let side = sides.get(&key).ok_or(ActivationError::Unavailable)?;
    let member = mcp_overlay::member(side, name)
        .map_err(|_| ActivationError::Unavailable)?
        .ok_or(ActivationError::Unavailable)?;
    Ok(Zeroizing::new(member.to_vec()))
}
