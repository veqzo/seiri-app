//! Antigravity profile planning and activation using identity-bound transaction roots.
use super::{
    acknowledge, antigravity_state, charge, desired_agent_files_for, key, mcp, ActivationError,
    ActivationView, Archives, ChangeSummary, Desired, DesiredFiles, Location, SkillMode,
};
use crate::{
    backup_crypto::Vault,
    file_transactions::{
        AntigravityRoots, FileChange, FileTransactions, TargetFile, TransactionRecord,
    },
    profile_store::{unique_id, ProfileStore},
    profiles::{AgentId, Scope},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::Arc,
};

pub struct AntigravityDraft {
    pub view: ActivationView,
    pub plan: Option<AntigravityPlan>,
}

/// Recovery information is independent of the profile currently being previewed.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityStatus {
    pub undo_transaction: Option<String>,
    pub recovery_required: bool,
    pub other_recovery_required: bool,
    pub mcp_release: bool,
}

pub fn antigravity_status_with_vault(
    roots: AntigravityRoots,
    vault: Arc<dyn Vault>,
) -> Result<AntigravityStatus, ActivationError> {
    let store = FileTransactions::open_antigravity_with_keys(roots, vault)?;
    if store.pending_group()?.is_some() {
        return Err(ActivationError::GroupPending);
    }
    let recovery_required = store.has_pending()?;
    if recovery_required {
        let matching_scope = store.pending_antigravity_identity()? == store.scope_identity()
            && store.has_antigravity_pending()?;
        return Ok(AntigravityStatus {
            undo_transaction: None,
            recovery_required: matching_scope,
            other_recovery_required: !matching_scope,
            mcp_release: matching_scope && store.pending_key_missing().unwrap_or(false),
        });
    }
    let bytes = store.read(&TargetFile::AntigravityState)?;
    let state = antigravity_state::parse(bytes.as_deref())?;
    if let Some(state) = state {
        if store.is_group_record(&state.transaction) {
            return Err(ActivationError::GroupState);
        }
        if Some(state.antigravity_identity) != store.scope_identity()
            || super::committed(&store, &state.transaction)?
                .antigravity_state_after()?
                .as_ref()
                != bytes.as_ref()
        {
            return Err(ActivationError::Conflict);
        }
        store.bind_antigravity_skills(&state.skills)?;
        Ok(AntigravityStatus {
            undo_transaction: (!state.directory_only)
                .then(|| state.undo_transaction.unwrap_or(state.transaction)),
            recovery_required: false,
            other_recovery_required: false,
            mcp_release: state.mcp.is_some() && store.backup_key_unreadable()?,
        })
    } else {
        Ok(AntigravityStatus {
            undo_transaction: None,
            recovery_required: false,
            other_recovery_required: false,
            mcp_release: false,
        })
    }
}

pub struct AntigravityPlan {
    pub(super) transactions: FileTransactions,
    seiri: PathBuf,
    vault: Arc<dyn Vault>,
    profile: String,
    profile_source: String,
    desired: DesiredFiles,
    resolved: BTreeMap<String, crate::mcp_overlay::Bytes>,
    pub(super) id: String,
    pub(super) changes: Vec<FileChange>,
    names: Vec<String>,
    mcp_index: Option<usize>,
    pub(super) new_skills: BTreeSet<String>,
}

pub fn prepare_antigravity_with_vault(
    profiles: &ProfileStore,
    roots: AntigravityRoots,
    name: &str,
    _mode: SkillMode,
    vault: Arc<dyn Vault>,
) -> AntigravityDraft {
    prepare_antigravity_inner(profiles, roots, name, vault, None)
}

/// `group` is the id of a mixed activation (ADR 0037): the plan uses that id and the group
/// gate; every other check is the single-scope check.
pub(super) fn prepare_antigravity_inner(
    profiles: &ProfileStore,
    roots: AntigravityRoots,
    name: &str,
    vault: Arc<dyn Vault>,
    group: Option<&str>,
) -> AntigravityDraft {
    let mut view = ActivationView::empty();
    let result = (|| {
        let seiri = roots.seiri_path().to_owned();
        let document = profiles
            .load(name)
            .map_err(|_| ActivationError::Unavailable)?;
        let desired = desired_agent_files_for(
            &document,
            &seiri,
            Scope::Global,
            AgentId::Antigravity,
            group.is_some(),
        )?;
        let initial = FileTransactions::open_antigravity_with_keys(roots, vault.clone())?;
        if desired.values().any(|file| {
            file.target == TargetFile::AntigravityInstructions && file.bytes.len() > 24_000
        }) {
            view.shadowing
                .push("AGENTS.md exceeds the 24,000-byte Antigravity instruction limit.".into());
        }
        view.recovery_required = initial.has_pending()?;
        if view.recovery_required {
            view.mcp_release = initial.pending_key_missing().unwrap_or(false);
            return Err(
                if initial.pending_link_recovery_blocked().unwrap_or(false) {
                    ActivationError::SkillLinkRecovery
                } else {
                    ActivationError::RecoveryRequired
                },
            );
        }
        let state_bytes = initial.read(&TargetFile::AntigravityState)?;
        let state = antigravity_state::parse(state_bytes.as_deref())?;
        if let Some(state) = &state {
            if Some(state.antigravity_identity) != initial.scope_identity()
                || super::committed(&initial, &state.transaction)?
                    .antigravity_state_after()?
                    .as_ref()
                    != state_bytes.as_ref()
            {
                return Err(ActivationError::Conflict);
            }
        }
        if let Some(state) = &state {
            initial.bind_antigravity_skills(&state.skills)?;
        }
        let transactions = initial;
        let mut reads = desired.values().map(|file| file.bytes.len()).sum::<usize>()
            + state_bytes.as_ref().map_or(0, Vec::len);
        let mut archives = Archives {
            store: &transactions,
            records: BTreeMap::new(),
            reads: &mut reads,
        };
        let mut old = BTreeMap::new();
        let mut owned_mcp = None;
        let mut mcp_released = false;
        if let Some(mut state) = state {
            mcp_released = state.mcp_released;
            view.mcp_release = state.mcp.is_some();
            if !state.directory_only {
                view.active_profile = Some(state.profile);
                view.undo_transaction = state.undo_transaction.clone().or(Some(state.transaction));
            }
            owned_mcp = state.mcp.take();
            for file in state.files {
                old.insert(key(&file.target)?, file);
            }
        }
        let id = group.map_or_else(unique_id, str::to_owned);
        let sources = copy_desired(&desired);
        let mut new_skills = BTreeSet::new();
        for file in desired.values() {
            if let TargetFile::AntigravitySkill { name, .. } = &file.target {
                let prefix = format!("skills/{name}/");
                if !old.keys().any(|path| path.starts_with(&prefix))
                    && !transactions
                        .antigravity_skill_identities()?
                        .contains_key(name)
                {
                    if transactions.antigravity_skill_exists(name)? {
                        return Err(if transactions.antigravity_skill_is_directory(name)? {
                            ActivationError::SkillFolderExists
                        } else {
                            ActivationError::Conflict
                        });
                    }
                    new_skills.insert(name.clone());
                }
            }
        }
        let (files, mut changes) =
            plan_files(&transactions, desired, old, &mut archives, &id, &mut view)?;
        super::ensure_preview_links(&changes)?;
        let mcp_index =
            (!document.summary().mcp.is_empty() || owned_mcp.is_some()).then_some(changes.len());
        let mcp = mcp::plan_antigravity(
            &transactions,
            vault.as_ref(),
            &seiri,
            &document.summary().mcp,
            owned_mcp,
            &mut archives,
            &id,
            &mut view,
            &mut changes,
        )?;
        view.managed_files = files.len();
        let state = antigravity_state::State {
            version: 1,
            directory_only: false,
            skills: transactions.antigravity_skill_identities()?,
            agent: antigravity_state::Agent::Antigravity,
            profile: name.into(),
            transaction: id.clone(),
            undo_transaction: Some(id.clone()),
            mcp_released: mcp_released && mcp.ownership.is_none(),
            antigravity_identity: transactions
                .scope_identity()
                .ok_or(ActivationError::Unavailable)?,
            files,
            mcp: mcp.ownership,
        };
        changes.push(FileChange {
            target: TargetFile::AntigravityState,
            expected: state_bytes,
            replacement: Some(
                serde_json::to_vec(&state).map_err(|_| ActivationError::Unavailable)?,
            ),
        });
        crate::file_transactions::validate_changes(&changes)?;
        Ok(AntigravityPlan {
            transactions,
            seiri,
            vault,
            profile: name.into(),
            profile_source: document.to_toml(),
            desired: sources,
            resolved: mcp.resolved,
            id,
            changes,
            names: document.summary().mcp.clone(),
            mcp_index,
            new_skills,
        })
    })();
    match result {
        Ok(plan) => AntigravityDraft {
            view: ActivationView {
                mcp_release: false,
                ..view
            },
            plan: Some(plan),
        },
        Err(error) => {
            view.mcp_release &= error == ActivationError::Keyring
                || (view.recovery_required
                    && matches!(
                        error,
                        ActivationError::RecoveryRequired | ActivationError::SkillLinkRecovery
                    ));
            view.changes.clear();
            view.blockers.push(error.to_string());
            AntigravityDraft { view, plan: None }
        }
    }
}

fn copy_desired(desired: &DesiredFiles) -> DesiredFiles {
    desired
        .iter()
        .map(|(k, v)| {
            (
                k.clone(),
                Desired {
                    target: v.target.clone(),
                    bytes: v.bytes.clone(),
                },
            )
        })
        .collect()
}

impl AntigravityPlan {
    pub fn apply(
        self,
        profiles: &ProfileStore,
        acknowledged: bool,
    ) -> Result<TransactionRecord, ActivationError> {
        acknowledge(acknowledged)?;
        self.revalidate(profiles, false)?;
        self.transactions
            .apply_antigravity_named(self.id, self.changes, &self.new_skills, bind_skills)
            .map_err(Into::into)
    }

    /// The reloaded profile, library files, MCP values and absent new skills must still
    /// match the plan.
    pub(super) fn revalidate(
        &self,
        profiles: &ProfileStore,
        group: bool,
    ) -> Result<(), ActivationError> {
        let document = profiles
            .load(&self.profile)
            .map_err(|_| ActivationError::Conflict)?;
        if document.to_toml() != self.profile_source {
            return Err(ActivationError::Conflict);
        }
        let actual = desired_agent_files_for(
            &document,
            &self.seiri,
            Scope::Global,
            AgentId::Antigravity,
            group,
        )?;
        if actual.len() != self.desired.len()
            || actual.iter().any(|(key, item)| {
                self.desired
                    .get(key)
                    .is_none_or(|old| old.target != item.target || old.bytes != item.bytes)
            })
        {
            return Err(ActivationError::Conflict);
        }
        if self.mcp_index.is_some()
            && mcp::resolve_antigravity(&self.seiri, &self.names, self.vault.as_ref())?
                != self.resolved
        {
            return Err(ActivationError::Conflict);
        }
        for name in &self.new_skills {
            if self.transactions.antigravity_skill_exists(name)? {
                return Err(ActivationError::Conflict);
            }
        }
        Ok(())
    }
}

/// Writes the created skill directory bindings into the planned Antigravity state.
#[allow(clippy::ptr_arg)] // the finalize hook type is fixed by `SkillFinalize`
pub(super) fn bind_skills(
    bindings: &BTreeMap<String, (u64, u64)>,
    changes: &mut Vec<FileChange>,
) -> Result<(), crate::file_transactions::TransactionError> {
    use crate::file_transactions::TransactionError::Invalid;
    let change = changes
        .iter_mut()
        .find(|c| c.target == TargetFile::AntigravityState)
        .ok_or(Invalid)?;
    let mut state = antigravity_state::parse(change.replacement.as_deref())
        .map_err(|_| Invalid)?
        .ok_or(Invalid)?;
    state.skills = bindings.clone();
    let bytes = serde_json::to_vec(&state).map_err(|_| Invalid)?;
    antigravity_state::parse(Some(&bytes)).map_err(|_| Invalid)?;
    change.replacement = Some(bytes);
    Ok(())
}

fn plan_files(
    store: &FileTransactions,
    mut desired: DesiredFiles,
    mut old: BTreeMap<String, super::codex_state::ManagedFile>,
    archives: &mut Archives<'_>,
    id: &str,
    view: &mut ActivationView,
) -> Result<(Vec<super::codex_state::ManagedFile>, Vec<FileChange>), ActivationError> {
    let names: BTreeSet<_> = desired.keys().chain(old.keys()).cloned().collect();
    if names.len() > 4094 {
        return Err(ActivationError::Limit);
    }
    let mut files = Vec::new();
    let mut changes = Vec::new();
    for name in names {
        let wanted = desired.remove(&name);
        let managed = old.remove(&name);
        let target = wanted
            .as_ref()
            .map(|v| v.target.clone())
            .or_else(|| managed.as_ref().map(|v| v.target.clone()))
            .ok_or(ActivationError::Unavailable)?;
        let current = store.read(&target)?;
        charge(archives.reads, current.as_ref().map_or(0, Vec::len))?;
        if managed.is_none()
            && matches!(target, TargetFile::AntigravitySkill { .. })
            && current.is_some()
        {
            return Err(ActivationError::Conflict);
        }
        if let Some(file) = &managed {
            let expected =
                archives.side(&file.current.record, file.current.index, false, &target)?;
            if expected.is_none() || expected != current {
                return Err(ActivationError::Conflict);
            }
        }
        if target == TargetFile::AntigravityInstructions
            && current
                .as_ref()
                .is_some_and(|bytes| super::has_instruction_sections(bytes))
        {
            return Err(ActivationError::InstructionSections);
        }
        let index = changes.len();
        let restoring = wanted.is_none();
        let replacement = if let Some(wanted) = wanted {
            let baseline = managed.map(|file| file.baseline).unwrap_or(Location {
                record: id.into(),
                index,
            });
            files.push(super::codex_state::ManagedFile {
                target: target.clone(),
                baseline,
                current: Location {
                    record: id.into(),
                    index,
                },
            });
            Some(wanted.bytes)
        } else {
            let baseline = managed.ok_or(ActivationError::Unavailable)?.baseline;
            archives.side(&baseline.record, baseline.index, true, &target)?
        };
        if current != replacement {
            view.changes.push(ChangeSummary {
                target: format!("Antigravity: {name}"),
                action: if restoring {
                    if replacement.is_some() {
                        "restore"
                    } else {
                        "remove"
                    }
                } else if current.is_none() {
                    "create"
                } else {
                    "replace"
                },
            });
        }
        changes.push(FileChange {
            target,
            expected: current,
            replacement,
        });
    }
    Ok((files, changes))
}
