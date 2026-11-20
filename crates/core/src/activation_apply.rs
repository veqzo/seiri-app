//! File-profile composition. Payloads remain native; state joins the file journal.
use crate::{
    activation::{self, Budget},
    backup_crypto::Vault,
    file_transactions::{
        self, FileChange, FileTransactions, ProjectScope, TargetFile, TransactionArchive,
        TransactionError, TransactionRecord,
    },
    library::Kind,
    mcp::NativeSecretStore,
    mcp_overlay::{Bytes, McpRow},
    profile_store::{unique_id, validate_name, ProfileStore},
    profiles::{AgentId, ProfileDocument, Scope},
    safe_fs,
    settings_overlay::{self, SettingRow, SettingsOwnership},
};

use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Arc,
};

mod antigravity_profile;
mod antigravity_state;
pub(crate) use antigravity_state::validate as validate_antigravity_state;
mod antigravity_undo;
pub use antigravity_profile::{
    antigravity_status_with_vault, prepare_antigravity_with_vault, AntigravityDraft,
    AntigravityPlan, AntigravityStatus,
};
pub use antigravity_state::recover_antigravity_with_vault;
pub use antigravity_undo::undo_antigravity_with_vault;
mod codex_mcp;
mod codex_profile;
mod codex_state;
mod codex_undo;
mod desired;
mod error;
mod group;
mod group_status;
mod links;
mod mcp;
mod plan_cache;
mod project;
mod release;
pub use codex_profile::{prepare_codex_with_vault, CodexDraft, CodexPlan};
pub use codex_state::{recover_codex_with_vault, release_codex_mcp_with_vault};
pub use codex_undo::undo_codex_with_vault;
#[cfg(test)]
use desired::desired_agent_files;
use desired::{desired_agent_files_for, desired_files, is_group_targets};
pub use error::ActivationError;
pub use group::{
    prepare_group_with_vault, recover_group_with_vault, undo_group_with_vault, GroupDraft,
    GroupPlan, GroupRoots,
};
pub use group_status::{group_status_with_vault, GroupStatus};
pub(crate) use links::SkillLinks;
use links::{fold_link, plan_links};
pub use plan_cache::{PlanCache, PreparedView, ProjectPreview};
pub use project::{
    active_profile, pending_scope, prepare_project, prepare_project_with_vault, release_project,
    undo_project, undo_project_with_vault,
};
pub use release::{release_mcp, release_mcp_coordinated_with_vault, release_mcp_with_vault};

const MAX_READS: usize = 128 * 1024 * 1024;
const MAX_ARCHIVES: usize = 32;

/// How a new skill reaches `~/.claude/skills/<name>` ([ADR 0024]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SkillMode {
    Copy,
    Link,
}
/// Use copies until link changes can be recovered without racing external edits.
pub const DEFAULT_SKILL_MODE: SkillMode = SkillMode::Copy;

fn effective_skill_mode(_mode: SkillMode, _windows: bool) -> SkillMode {
    SkillMode::Copy
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivationView {
    pub active_profile: Option<String>,
    pub undo_transaction: Option<String>,
    pub recovery_required: bool,
    /// A lost or unusable backup key blocks the plan or the recovery (ADR 0026).
    pub mcp_release: bool,
    /// The managed Codex MCP block has drifted and can be relinquished.
    pub mcp_drift_release: bool,
    pub blockers: Vec<String>,
    pub changes: Vec<ChangeSummary>,
    pub settings: Vec<SettingRow>,
    pub mcp: Vec<McpRow>,
    pub managed_files: usize,
    pub running_sessions: usize,
    pub sessions_unverified: bool,
    /// Project scope only: names that another scope also uses (ADR 0027). Never blocks.
    pub shadowing: Vec<String>,
}
impl ActivationView {
    fn empty() -> Self {
        Self {
            active_profile: None,
            undo_transaction: None,
            recovery_required: false,
            mcp_release: false,
            mcp_drift_release: false,
            blockers: vec![],
            changes: vec![],
            settings: vec![],
            mcp: vec![],
            managed_files: 0,
            running_sessions: 0,
            sessions_unverified: false,
            shadowing: vec![],
        }
    }
}
#[derive(Serialize)]
pub struct ChangeSummary {
    pub target: String,
    pub action: &'static str,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Location {
    record: String,
    index: usize,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManagedFile {
    target: TargetFile,
    baseline: Location,
    index: usize,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManagedState {
    version: u8,
    profile: String,
    transaction: String,
    files: Vec<ManagedFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    settings: Option<SettingsOwnership>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mcp: Option<mcp::McpOwnership>,
}

pub struct Draft {
    pub view: ActivationView,
    pub plan: Option<PreparedActivation>,
}
pub struct PreparedActivation {
    profile: String,
    profile_source: String,
    id: String,
    changes: Vec<FileChange>,
    sources: BTreeMap<String, usize>,
    links: BTreeMap<String, LinkPlan>,
    /// The resolved MCP values; `apply` resolves again and compares.
    mcp: BTreeMap<String, Bytes>,
    vault: Arc<dyn Vault>,
    /// Set for a project plan; only `apply_project` accepts it.
    project: Option<ProjectScope>,
}
/// A linked skill: its snapshot id and the files the snapshot holds.
struct LinkPlan {
    id: String,
    files: Vec<SkillFile>,
    new: bool,
}
type SkillFile = (Vec<String>, Vec<u8>);
struct Desired {
    target: TargetFile,
    bytes: Vec<u8>,
}
type DesiredFiles = BTreeMap<String, Desired>;

pub fn prepare(store: &ProfileStore, seiri: &Path, claude: &Path, name: &str) -> Draft {
    prepare_with(store, seiri, claude, name, DEFAULT_SKILL_MODE)
}

pub fn prepare_with(
    store: &ProfileStore,
    seiri: &Path,
    claude: &Path,
    name: &str,
    mode: SkillMode,
) -> Draft {
    prepare_with_vault(
        store,
        seiri,
        claude,
        name,
        mode,
        Arc::new(NativeSecretStore),
    )
}

/// `vault` resolves MCP secrets and holds the backup key for `~/.claude.json` sides.
pub fn prepare_with_vault(
    store: &ProfileStore,
    seiri: &Path,
    claude: &Path,
    name: &str,
    mode: SkillMode,
    vault: Arc<dyn Vault>,
) -> Draft {
    prepare_inner(store, seiri, claude, name, mode, vault, None)
}

/// `group` is the id of a mixed activation (ADR 0037): the plan then uses that id and the
/// group gate, and refuses links.
fn prepare_inner(
    store: &ProfileStore,
    seiri: &Path,
    claude: &Path,
    name: &str,
    mode: SkillMode,
    vault: Arc<dyn Vault>,
    group: Option<&str>,
) -> Draft {
    let mut view = ActivationView::empty();
    let sessions = crate::session_detect::scan(claude);
    view.running_sessions = sessions.running;
    view.sessions_unverified = sessions.unverified;
    let plan = (|| -> Result<PreparedActivation, ActivationError> {
        let transactions = FileTransactions::open_with_keys(seiri, claude, vault.clone())?;
        view.recovery_required = transactions.has_pending()?;
        if view.recovery_required {
            view.mcp_release = transactions.pending_key_missing().unwrap_or(false);
            return Err(
                if transactions
                    .pending_link_recovery_blocked()
                    .unwrap_or(false)
                {
                    ActivationError::SkillLinkRecovery
                } else {
                    ActivationError::RecoveryRequired
                },
            );
        }
        let state_bytes = transactions.read(&TargetFile::ActivationState)?;
        let state = parse_state(state_bytes.as_deref())?;
        if let Some(state) = &state {
            view.active_profile = Some(state.profile.clone());
            view.undo_transaction = Some(state.transaction.clone());
            // Offered only when a keyring error below blocks the plan.
            view.mcp_release = state.mcp.is_some();
        }
        let document = store.load(name).map_err(|_| ActivationError::Unavailable)?;
        let mut desired = desired_agent_files_for(
            &document,
            seiri,
            Scope::Global,
            AgentId::Claude,
            group.is_some(),
        )?;
        let mut reads = desired.values().map(|file| file.bytes.len()).sum::<usize>()
            + state_bytes.as_ref().map_or(0, Vec::len);
        let mut archives = Archives {
            store: &transactions,
            records: BTreeMap::new(),
            reads: &mut reads,
        };
        let mut old = BTreeMap::new();
        let mut owned_settings = None;
        let mut owned_mcp = None;
        if let Some(mut state) = state {
            owned_settings = state.settings.take();
            owned_mcp = state.mcp.take();
            let archived = archives.state(&state.transaction)?;
            if archived.as_ref() != state_bytes.as_ref() {
                return Err(ActivationError::Conflict);
            }
            for file in state.files {
                old.insert(key(&file.target)?, file);
            }
        }
        let id = group.map_or_else(unique_id, str::to_owned);
        let links = plan_links(
            &transactions,
            seiri,
            &mut desired,
            &old,
            mode,
            &id,
            archives.reads,
        )?;
        if group.is_some() && !links.is_empty() {
            return Err(ActivationError::Unsupported);
        }
        let FilePlan {
            files,
            mut changes,
            sources,
        } = plan_files(
            &transactions,
            desired,
            old,
            &mut archives,
            &id,
            &mut view,
            |target| {
                let link = matches!(target, TargetFile::SkillLink { .. });
                Ok(format!(
                    "~/.claude/{}{}",
                    key(target)?,
                    if link { "/ (link)" } else { "" }
                ))
            },
        )?;
        ensure_preview_links(&changes)?;
        let settings = plan_settings(
            &transactions,
            &document,
            owned_settings.as_ref(),
            &mut view,
            &mut changes,
            "~/.claude/settings.json",
        )?;
        let mcp = mcp::plan(
            &transactions,
            vault.as_ref(),
            seiri,
            &document.summary().mcp,
            crate::mcp_overlay::Scope::Global,
            owned_mcp,
            &mut archives,
            &id,
            &mut view,
            &mut changes,
        )?;
        view.managed_files = files.len();
        let state = ManagedState {
            version: 4,
            profile: name.into(),
            transaction: id.clone(),
            files,
            settings,
            mcp: mcp.ownership,
        };
        let encoded = serde_json::to_vec(&state).map_err(|_| ActivationError::Unavailable)?;
        changes.push(FileChange {
            target: TargetFile::ActivationState,
            expected: state_bytes,
            replacement: Some(encoded),
        });
        file_transactions::validate_changes(&changes)?;
        Ok(PreparedActivation {
            profile: name.into(),
            profile_source: document.to_toml(),
            id,
            changes,
            sources,
            links,
            mcp: mcp.resolved,
            vault,
            project: None,
        })
    })();
    match plan {
        Ok(plan) => Draft {
            view: ActivationView {
                mcp_release: false,
                ..view
            },
            plan: Some(plan),
        },
        Err(error) => {
            view.mcp_release &= error == ActivationError::Keyring
                || (matches!(
                    error,
                    ActivationError::RecoveryRequired | ActivationError::SkillLinkRecovery
                ) && view.recovery_required);
            view.changes.clear();
            view.settings.clear();
            view.mcp.clear();
            view.blockers.push(error.to_string());
            Draft { view, plan: None }
        }
    }
}

fn ensure_preview_links(changes: &[FileChange]) -> Result<(), ActivationError> {
    file_transactions::guard_link_changes(changes).map_err(Into::into)
}

impl PreparedActivation {
    pub fn apply(
        self,
        store: &ProfileStore,
        seiri: &Path,
        claude: &Path,
        acknowledged: bool,
    ) -> Result<TransactionRecord, ActivationError> {
        acknowledge(acknowledged)?;
        self.revalidate(store, seiri, false)?;
        let transactions = FileTransactions::open_with_keys(seiri, claude, self.vault.clone())?;
        file_transactions::guard_link_changes(&self.changes)?;
        for (name, link) in &self.links {
            if link.new {
                transactions.write_snapshot(&self.id, name, &link.files)?;
            } else if snapshot_files(seiri, &link.id, name, &mut 0)? != link.files {
                return Err(ActivationError::Conflict);
            }
        }
        transactions
            .apply_named(self.id, self.changes)
            .map_err(Into::into)
    }
}

impl PreparedActivation {
    /// The reloaded profile, library files and MCP values must still match the plan.
    fn revalidate(
        &self,
        store: &ProfileStore,
        seiri: &Path,
        group: bool,
    ) -> Result<(), ActivationError> {
        let document = store
            .load(&self.profile)
            .map_err(|_| ActivationError::Conflict)?;
        if document.to_toml() != self.profile_source {
            return Err(ActivationError::Conflict);
        }
        if self.project.is_some() {
            return Err(ActivationError::Conflict);
        }
        let mut desired =
            desired_agent_files_for(&document, seiri, Scope::Global, AgentId::Claude, group)
                .map_err(|_| ActivationError::Conflict)?;
        for (name, link) in &self.links {
            if fold_link(&mut desired, name, &link.id)? != link.files {
                return Err(ActivationError::Conflict);
            }
        }
        self.check_sources(&desired)?;
        let names: Vec<String> = self.mcp.keys().cloned().collect();
        if document.summary().mcp.iter().collect::<BTreeSet<_>>() != names.iter().collect()
            || mcp::resolve(seiri, &names, self.vault.as_ref())? != self.mcp
        {
            return Err(ActivationError::Conflict);
        }
        Ok(())
    }

    /// The reloaded profile must still produce the planned bytes.
    fn check_sources(&self, desired: &DesiredFiles) -> Result<(), ActivationError> {
        if desired.len() != self.sources.len() {
            return Err(ActivationError::Conflict);
        }
        for (key, index) in &self.sources {
            let planned = self
                .changes
                .get(*index)
                .ok_or(ActivationError::Conflict)?
                .replacement
                .as_ref();
            if desired.get(key).map(|file| &file.bytes) != planned {
                return Err(ActivationError::Conflict);
            }
        }
        Ok(())
    }
}

pub fn undo(
    seiri: &Path,
    claude: &Path,
    id: &str,
    acknowledged: bool,
) -> Result<TransactionRecord, ActivationError> {
    undo_with_vault(seiri, claude, id, acknowledged, Arc::new(NativeSecretStore))
}
pub fn undo_with_vault(
    seiri: &Path,
    claude: &Path,
    id: &str,
    acknowledged: bool,
    vault: Arc<dyn Vault>,
) -> Result<TransactionRecord, ActivationError> {
    acknowledge(acknowledged)?;
    let transactions = FileTransactions::open_with_keys(seiri, claude, vault)?;
    let bytes = transactions.read(&TargetFile::ActivationState)?;
    let state = parse_state(bytes.as_deref())?.ok_or(ActivationError::Conflict)?;
    if state.transaction != id {
        return Err(ActivationError::Conflict);
    }
    if transactions.is_group_record(id) {
        return Err(ActivationError::GroupState);
    }
    transactions.undo(id).map_err(Into::into)
}
pub fn recover(seiri: &Path, claude: &Path, acknowledged: bool) -> Result<(), ActivationError> {
    recover_with_vault(seiri, claude, acknowledged, Arc::new(NativeSecretStore))
}
pub fn recover_with_vault(
    seiri: &Path,
    claude: &Path,
    acknowledged: bool,
    vault: Arc<dyn Vault>,
) -> Result<(), ActivationError> {
    acknowledge(acknowledged)?;
    let transactions = FileTransactions::open_with_keys(seiri, claude, vault.clone())?;
    if let Some(id) = transactions.pending_project()? {
        return project::recover(seiri, claude, &id, vault);
    }
    transactions
        .recover_legacy()
        .map(|_| ())
        .map_err(Into::into)
}
fn acknowledge(value: bool) -> Result<(), ActivationError> {
    if value {
        Ok(())
    } else {
        Err(ActivationError::Acknowledge)
    }
}

struct FilePlan {
    files: Vec<ManagedFile>,
    changes: Vec<FileChange>,
    sources: BTreeMap<String, usize>,
}

/// Diffs the desired files against the managed files and the current bytes.
fn plan_files(
    transactions: &FileTransactions,
    mut desired: DesiredFiles,
    mut old: BTreeMap<String, ManagedFile>,
    archives: &mut Archives,
    id: &str,
    view: &mut ActivationView,
    label: impl Fn(&TargetFile) -> Result<String, ActivationError>,
) -> Result<FilePlan, ActivationError> {
    let names: BTreeSet<_> = desired.keys().chain(old.keys()).cloned().collect();
    if names.len() > 4095 {
        return Err(ActivationError::Limit);
    }
    let mut files = Vec::new();
    let mut changes = Vec::new();
    let mut sources = BTreeMap::new();
    for name in names {
        let wanted = desired.remove(&name);
        let managed = old.remove(&name);
        let target = wanted
            .as_ref()
            .map(|file| file.target.clone())
            .or_else(|| managed.as_ref().map(|file| file.target.clone()))
            .ok_or(ActivationError::Unavailable)?;
        let current = transactions.read(&target)?;
        charge(archives.reads, current.as_ref().map_or(0, Vec::len))?;
        if let Some(file) = &managed {
            let expected = archives.side(
                view.undo_transaction
                    .as_deref()
                    .ok_or(ActivationError::Unavailable)?,
                file.index,
                false,
                &target,
            )?;
            if expected.is_none() || current != expected {
                if transactions.is_global_claude_file(&target) {
                    if wanted.is_none() {
                        let baseline = &file.baseline;
                        let replacement =
                            archives.side(&baseline.record, baseline.index, true, &target)?;
                        if current == replacement {
                            changes.push(FileChange {
                                target,
                                expected: current,
                                replacement,
                            });
                            continue;
                        }
                    }
                    return Err(ActivationError::ManagedFileChanged);
                }
                return Err(ActivationError::Conflict);
            }
        }
        if target == TargetFile::Instructions
            && current
                .as_ref()
                .is_some_and(|bytes| has_instruction_sections(bytes))
        {
            return Err(ActivationError::InstructionSections);
        }
        let index = changes.len();
        let restoring = wanted.is_none();
        let replacement = if let Some(wanted) = wanted {
            sources.insert(name, index);
            let baseline = managed.map(|file| file.baseline).unwrap_or(Location {
                record: id.to_owned(),
                index,
            });
            files.push(ManagedFile {
                target: target.clone(),
                baseline,
                index,
            });
            Some(wanted.bytes)
        } else {
            let baseline = managed.ok_or(ActivationError::Unavailable)?.baseline;
            archives.side(&baseline.record, baseline.index, true, &target)?
        };
        if current != replacement {
            let action = if restoring {
                if replacement.is_some() {
                    "restore"
                } else {
                    "remove"
                }
            } else if current.is_none() {
                "create"
            } else {
                "replace"
            };
            view.changes.push(ChangeSummary {
                target: label(&target)?,
                action,
            });
        }
        changes.push(FileChange {
            target,
            expected: current,
            replacement,
        });
    }
    Ok(FilePlan {
        files,
        changes,
        sources,
    })
}

/// Plans the settings overlay; adds a change only when the bytes differ.
fn plan_settings(
    transactions: &FileTransactions,
    document: &ProfileDocument,
    owned: Option<&SettingsOwnership>,
    view: &mut ActivationView,
    changes: &mut Vec<FileChange>,
    label: &str,
) -> Result<Option<SettingsOwnership>, ActivationError> {
    let wanted = settings_overlay::desired(document.settings_table())
        .map_err(|_| ActivationError::SettingsKey)?;
    if wanted.is_empty() && owned.is_none() {
        return Ok(None);
    }
    let current = transactions
        .read(&TargetFile::Settings)
        .map_err(|error| match error {
            TransactionError::RecoveryRequired => ActivationError::RecoveryRequired,
            _ => ActivationError::SettingsFile,
        })?;
    let outcome = settings_overlay::plan(current.as_deref(), &wanted, owned)
        .map_err(|_| ActivationError::SettingsFile)?;
    view.settings = outcome.rows;
    if outcome.bytes != current {
        view.changes.push(ChangeSummary {
            target: label.into(),
            action: match (&current, &outcome.bytes) {
                (None, _) => "create",
                (_, None) => "remove",
                _ => "replace",
            },
        });
        changes.push(FileChange {
            target: TargetFile::Settings,
            expected: current,
            replacement: outcome.bytes,
        });
    }
    Ok(outcome.owned)
}

fn parse_state(bytes: Option<&[u8]>) -> Result<Option<ManagedState>, ActivationError> {
    bytes
        .map(|bytes| {
            let state: ManagedState =
                serde_json::from_slice(bytes).map_err(|_| ActivationError::Unavailable)?;
            if !matches!(state.version, 1..=4)
                || state
                    .settings
                    .as_ref()
                    .is_some_and(|owned| state.version < 3 || !owned.valid())
                || state
                    .mcp
                    .as_ref()
                    .is_some_and(|owned| state.version < 4 || !owned.valid())
                || validate_name(&state.profile).is_err()
                || !file_transactions::valid_id(&state.transaction)
                || state.files.len() > 4095
            {
                return Err(ActivationError::Unavailable);
            }
            let mut checks = Vec::new();
            for file in &state.files {
                if matches!(
                    file.target,
                    TargetFile::ActivationState
                        | TargetFile::Settings
                        | TargetFile::McpConfig
                        | TargetFile::CodexMcpConfig
                        | TargetFile::AntigravityMcpConfig
                ) || (state.version == 1 && matches!(file.target, TargetFile::SkillLink { .. }))
                    || file.index >= 4096
                    || file.baseline.index >= 4096
                    || !file_transactions::valid_id(&file.baseline.record)
                {
                    return Err(ActivationError::Unavailable);
                }
                checks.push(FileChange {
                    target: file.target.clone(),
                    expected: None,
                    replacement: None,
                });
            }
            file_transactions::validate_changes(&checks)?;
            Ok(state)
        })
        .transpose()
}

fn snapshot_files(
    seiri: &Path,
    id: &str,
    name: &str,
    reads: &mut usize,
) -> Result<Vec<SkillFile>, ActivationError> {
    if !file_transactions::valid_id(id) {
        return Err(ActivationError::Unavailable);
    }
    let root = safe_fs::open_root(&seiri.join("active").join(id));
    let mut budget = Budget::default();
    let entries = activation::snapshot(
        &root,
        &Path::new("skills").join(name),
        Kind::Skill,
        &mut budget,
    )
    .map_err(|_| ActivationError::Unavailable)?;
    let mut files = Vec::new();
    for (path, bytes) in entries {
        let Some(bytes) = bytes else {
            continue;
        };
        charge(reads, bytes.len())?;
        let components = path
            .iter()
            .map(|part| part.to_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()
            .ok_or(ActivationError::Unavailable)?;
        files.push((components, bytes));
    }
    files.sort();
    Ok(files)
}

fn insert(
    desired: &mut DesiredFiles,
    target: TargetFile,
    bytes: Vec<u8>,
) -> Result<(), ActivationError> {
    let key = key(&target).map_err(|_| ActivationError::Unsupported)?;
    if desired.insert(key, Desired { target, bytes }).is_some() || desired.len() > 4095 {
        return Err(ActivationError::Limit);
    }
    Ok(())
}
fn key(target: &TargetFile) -> Result<String, ActivationError> {
    Ok(target
        .path()?
        .iter()
        .map(|part| part.to_string_lossy())
        .collect::<Vec<_>>()
        .join("/"))
}
fn has_instruction_sections(bytes: &[u8]) -> bool {
    crate::instruction_sections::contains_reserved_marker(bytes)
}
fn charge(reads: &mut usize, bytes: usize) -> Result<(), ActivationError> {
    *reads = reads.checked_add(bytes).ok_or(ActivationError::Limit)?;
    if *reads > MAX_READS {
        Err(ActivationError::Limit)
    } else {
        Ok(())
    }
}

/// A completed single-scope record, or this scope's part of a completed group record
/// (ADR 0037), so a new activation can replace a setup that came from a group.
fn committed(store: &FileTransactions, id: &str) -> Result<TransactionArchive, ActivationError> {
    store.committed_or_participant(id).map_err(Into::into)
}

struct Archives<'a> {
    store: &'a FileTransactions,
    records: BTreeMap<String, TransactionArchive>,
    reads: &'a mut usize,
}
impl Archives<'_> {
    fn get(&mut self, id: &str) -> Result<&TransactionArchive, ActivationError> {
        if !self.records.contains_key(id) {
            if self.records.len() >= MAX_ARCHIVES {
                return Err(ActivationError::Limit);
            }
            let archive = committed(self.store, id)?;
            charge(self.reads, archive.manifest_bytes)?;
            self.records.insert(id.into(), archive);
        }
        self.records.get(id).ok_or(ActivationError::Unavailable)
    }
    fn side(
        &mut self,
        id: &str,
        index: usize,
        before: bool,
        target: &TargetFile,
    ) -> Result<Option<Vec<u8>>, ActivationError> {
        let bytes = self.get(id)?.side(index, before, target)?;
        charge(self.reads, bytes.as_ref().map_or(0, Vec::len))?;
        Ok(bytes)
    }
    fn state(&mut self, id: &str) -> Result<Option<Vec<u8>>, ActivationError> {
        let bytes = self.get(id)?.state_after()?;
        charge(self.reads, bytes.as_ref().map_or(0, Vec::len))?;
        Ok(bytes)
    }
}

#[cfg(test)]
mod group_gate_tests;
