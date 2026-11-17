//! MCP on/off for a global Claude profile ([ADR 0026]). Seiri owns single servers in
//! `~/.claude.json`; their values live only in encrypted backup sides.
use super::{charge, ActivationError, ActivationView, Archives, ChangeSummary, Location};
use crate::{
    backup_crypto::Vault,
    file_transactions::{FileChange, FileTransactions, TargetFile, TransactionError},
    mcp::McpLibrary,
    mcp_overlay::{self, Baseline, Bytes, Owned, Scope, ScopeError},
    profile_store::validate_name,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use zeroize::Zeroizing;

const MAX_SERVERS: usize = 512;
const EMPTY_OBJECT: &[u8] = b"{
}
";

fn file_error(antigravity: bool) -> ActivationError {
    if antigravity {
        ActivationError::AntigravityMcpFile
    } else {
        ActivationError::McpFile
    }
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct McpOwnership {
    /// `~/.claude.json` did not exist before Seiri wrote the first server.
    created_file: bool,
    /// `mcpServers` did not exist before Seiri wrote the first server.
    created_key: bool,
    servers: Vec<OwnedServer>,
}
#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct OwnedServer {
    name: String,
    /// The `mcpConfig` after side that holds the value Seiri wrote.
    written: Location,
    /// The `mcpConfig` before side that holds the original value; `None` if absent.
    baseline: Option<Location>,
}
impl McpOwnership {
    pub(super) fn names(&self) -> impl Iterator<Item = &str> {
        self.servers.iter().map(|s| s.name.as_str())
    }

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

/// A project scope with MCP servers (wanted or owned) needs a supported system.
pub(super) fn check_os(scope: Scope<'_>, os: &str) -> Result<(), ActivationError> {
    if scope != Scope::Global && !mcp_overlay::project_os_supported(os) {
        return Err(ActivationError::ProjectMcpOs);
    }
    Ok(())
}

/// Adds the `mcpConfig` change when the profile or the old state has servers. The change
/// joins also without new bytes, so every location points to an existing side.
#[allow(clippy::too_many_arguments)]
pub(super) fn plan(
    transactions: &FileTransactions,
    vault: &dyn Vault,
    seiri: &Path,
    names: &[String],
    scope: Scope<'_>,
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
    check_os(scope, std::env::consts::OS)?;
    let resolved = resolve(seiri, names, vault)?;
    let current = read_current(transactions, &TargetFile::McpConfig, archives)?;
    if scope != Scope::Global {
        mcp_overlay::check_project(current.as_deref(), scope).map_err(|error| match error {
            ScopeError::File => ActivationError::McpFile,
            ScopeError::Missing => ActivationError::ProjectMcpMember,
            ScopeError::Ambiguous => ActivationError::ProjectMcpAmbiguous,
        })?;
    }
    plan_resolved(
        &TargetFile::McpConfig,
        scope,
        current,
        resolved,
        owned,
        archives,
        id,
        view,
        changes,
    )
}

/// The Antigravity `mcp_config.json` change ([ADR 0036]). The live file is read and
/// validated before the library is touched, so a file that cannot be edited blocks
/// before any secret is read.
#[allow(clippy::too_many_arguments)]
pub(super) fn plan_antigravity(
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
    if names.len() > MAX_SERVERS {
        return Err(ActivationError::Limit);
    }
    let current = read_current(transactions, &TargetFile::AntigravityMcpConfig, archives)?;
    if let Some(bytes) = current.as_deref() {
        mcp_overlay::validate(bytes, Scope::Global)
            .map_err(|_| ActivationError::AntigravityMcpFile)?;
    }
    let resolved = resolve_antigravity(seiri, names, vault)?;
    plan_resolved(
        &TargetFile::AntigravityMcpConfig,
        Scope::Global,
        current,
        resolved,
        owned,
        archives,
        id,
        view,
        changes,
    )
}

/// The resolved Antigravity values, one compact JSON object per server.
pub(super) fn resolve_antigravity(
    seiri: &Path,
    names: &[String],
    vault: &dyn Vault,
) -> Result<BTreeMap<String, Bytes>, ActivationError> {
    McpLibrary::new(seiri.to_owned())
        .resolve_antigravity_profile(names, vault)
        .map_err(|_| ActivationError::McpUnavailable)
}

fn read_current(
    transactions: &FileTransactions,
    target: &TargetFile,
    archives: &mut Archives<'_>,
) -> Result<Zeroizing<Option<Vec<u8>>>, ActivationError> {
    let current = Zeroizing::new(transactions.read(target).map_err(|error| match error {
        TransactionError::RecoveryRequired => ActivationError::RecoveryRequired,
        TransactionError::Unavailable => ActivationError::Unavailable,
        _ if *target == TargetFile::AntigravityMcpConfig => ActivationError::AntigravityMcpFile,
        _ => ActivationError::McpFile,
    })?);
    charge(archives.reads, current.as_ref().map_or(0, Vec::len))?;
    Ok(current)
}

#[allow(clippy::too_many_arguments)]
fn plan_resolved(
    target: &TargetFile,
    scope: Scope<'_>,
    current: Zeroizing<Option<Vec<u8>>>,
    resolved: BTreeMap<String, Bytes>,
    owned: Option<McpOwnership>,
    archives: &mut Archives<'_>,
    id: &str,
    view: &mut ActivationView,
    changes: &mut Vec<FileChange>,
) -> Result<McpPlan, ActivationError> {
    let antigravity = *target == TargetFile::AntigravityMcpConfig;
    let index = changes.len();
    let (servers, created) = match owned {
        Some(owned) => (owned.servers, Some((owned.created_file, owned.created_key))),
        None => (Vec::new(), None),
    };
    // Each side is decrypted once, even when many servers point to it.
    let mut sides: BTreeMap<(String, usize, bool), Bytes> = BTreeMap::new();
    let mut values = Vec::with_capacity(servers.len());
    for server in &servers {
        let written = value(
            archives,
            &mut sides,
            target,
            scope,
            &server.written,
            false,
            &server.name,
        )?;
        let baseline = server
            .baseline
            .as_ref()
            .map(|location| {
                value(
                    archives,
                    &mut sides,
                    target,
                    scope,
                    location,
                    true,
                    &server.name,
                )
            })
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
    let mut outcome = if antigravity {
        mcp_overlay::plan_antigravity(current.as_deref(), scope, &resolved, &owned, created)
    } else {
        mcp_overlay::plan(current.as_deref(), scope, &resolved, &owned, created)
    }
    .map_err(|_| file_error(antigravity))?;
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
    // The live Antigravity config is never removed (no safe unlink): an empty object stays.
    let replacement = match outcome.bytes.take() {
        Some(mut bytes) => Some(std::mem::take(&mut *bytes)),
        None if antigravity && current.is_some() => Some(EMPTY_OBJECT.to_vec()),
        None => None,
    };
    if replacement != *current {
        view.changes.push(ChangeSummary {
            target: if antigravity {
                "Antigravity mcp_config.json · mcpServers"
            } else if scope == Scope::Global {
                "~/.claude.json · mcpServers"
            } else {
                "~/.claude.json · project mcpServers"
            }
            .into(),
            action: match (current.as_ref(), &replacement) {
                (None, _) => "create",
                (_, None) => "remove",
                _ => "replace",
            },
        });
    }
    let mut current = current;
    changes.push(FileChange {
        target: target.clone(),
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
    target: &TargetFile,
    scope: Scope<'_>,
    location: &Location,
    before: bool,
    name: &str,
) -> Result<Bytes, ActivationError> {
    let key = (location.record.clone(), location.index, before);
    if !sides.contains_key(&key) {
        let mut side = archives
            .side(&location.record, location.index, before, target)?
            .ok_or(ActivationError::Unavailable)?;
        sides.insert(key.clone(), Zeroizing::new(std::mem::take(&mut side)));
    }
    let side = sides.get(&key).ok_or(ActivationError::Unavailable)?;
    let member = mcp_overlay::member(side, scope, name)
        .map_err(|_| ActivationError::Unavailable)?
        .ok_or(ActivationError::Unavailable)?;
    Ok(Zeroizing::new(member.to_vec()))
}

#[cfg(test)]
mod tests {
    use super::{check_os, Scope};
    use crate::activation_apply::ActivationError;

    #[test]
    fn only_windows_writes_project_servers() {
        let project = Scope::Project {
            key: "C:/x",
            fold: true,
        };
        assert_eq!(check_os(project, "windows"), Ok(()));
        for os in ["macos", "linux", "freebsd", ""] {
            assert_eq!(
                check_os(project, os),
                Err(ActivationError::ProjectMcpOs),
                "{os}"
            );
            assert_eq!(check_os(Scope::Global, os), Ok(()), "{os}");
        }
    }
}
