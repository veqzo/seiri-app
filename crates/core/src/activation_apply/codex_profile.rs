//! Codex profile planning and activation using identity-bound transaction roots.
use super::{
    acknowledge, charge, codex_mcp, codex_state, desired_agent_files_for, insert, key,
    snapshot_files, ActivationError, ActivationView, Archives, ChangeSummary, Desired,
    DesiredFiles, LinkPlan, Location, SkillFile, SkillMode,
};
use crate::{
    backup_crypto::Vault,
    codex_toml,
    file_transactions::{
        CodexProfileRoots, FileChange, FileTransactions, TargetFile, TransactionRecord,
    },
    mcp::McpLibrary,
    profile_store::{unique_id, ProfileStore},
    profiles::{AgentId, Scope},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::Arc,
};

pub struct CodexDraft {
    pub view: ActivationView,
    pub plan: Option<CodexPlan>,
}

pub struct CodexPlan {
    pub(super) transactions: FileTransactions,
    seiri: PathBuf,
    vault: Arc<dyn Vault>,
    profile: String,
    profile_source: String,
    desired: DesiredFiles,
    pub(super) links: BTreeMap<String, LinkPlan>,
    pub(super) id: String,
    pub(super) changes: Vec<FileChange>,
    names: Vec<String>,
    mcp_index: Option<usize>,
}

pub fn prepare_codex_with_vault(
    profiles: &ProfileStore,
    roots: CodexProfileRoots,
    name: &str,
    mode: SkillMode,
    vault: Arc<dyn Vault>,
) -> CodexDraft {
    prepare_codex_inner(profiles, roots, name, mode, vault, None)
}

/// `group` is the id of a mixed activation (ADR 0037): the plan uses that id and the group
/// gate; every other check is the single-scope check.
pub(super) fn prepare_codex_inner(
    profiles: &ProfileStore,
    roots: CodexProfileRoots,
    name: &str,
    mode: SkillMode,
    vault: Arc<dyn Vault>,
    group: Option<&str>,
) -> CodexDraft {
    let mut view = ActivationView::empty();
    let result = (|| {
        let seiri = roots.seiri_path().to_owned();
        let document = profiles
            .load(name)
            .map_err(|_| ActivationError::Unavailable)?;
        let mut desired = desired_agent_files_for(
            &document,
            &seiri,
            Scope::Global,
            AgentId::Codex,
            group.is_some(),
        )?;
        let initial = FileTransactions::open_codex_profile_with_keys(roots, vault.clone())?;
        if desired
            .values()
            .any(|file| file.target == TargetFile::CodexInstructions)
        {
            if initial.codex_override_exists()? {
                view.shadowing
                    .push("AGENTS.override.md hides the generated AGENTS.md.".into());
            }
            if desired.values().any(|file| {
                file.target == TargetFile::CodexInstructions && file.bytes.len() > 32_768
            }) {
                view.shadowing.push(
                    "AGENTS.md exceeds the default 32,768-byte Codex instruction limit.".into(),
                );
            }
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
        let state_bytes = initial.read(&TargetFile::CodexState)?;
        let state = codex_state::parse(state_bytes.as_deref())?;
        if let Some(state) = &state {
            if Some(state.codex_identity) != initial.scope_identity()
                || Some(state.skill_root) != initial.skill_root_binding()
                || super::committed(&initial, &state.transaction)?
                    .codex_state_after()?
                    .as_ref()
                    != state_bytes.as_ref()
            {
                return Err(ActivationError::Conflict);
            }
        }
        let transactions = if document.summary().skills.is_empty() {
            initial
        } else {
            initial.create_codex_skills(state_bytes.as_deref())?
        };
        view.recovery_required = transactions.has_pending()?;
        if view.recovery_required {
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
            view.active_profile = Some(state.profile);
            view.undo_transaction = state.undo_transaction.clone().or(Some(state.transaction));
            owned_mcp = state.mcp.take();
            for file in state.files {
                old.insert(key(&file.target)?, file);
            }
        }
        let id = group.map_or_else(unique_id, str::to_owned);
        let sources = copy_desired(&desired);
        let mode = super::effective_skill_mode(mode, cfg!(windows));
        let links = plan_links(
            &transactions,
            &seiri,
            &mut desired,
            &old,
            mode,
            &id,
            archives.reads,
        )?;
        let (files, mut changes) =
            plan_files(&transactions, desired, old, &mut archives, &id, &mut view)?;
        super::ensure_preview_links(&changes)?;
        let mcp_index =
            (!document.summary().mcp.is_empty() || owned_mcp.is_some()).then_some(changes.len());
        let mcp = codex_mcp::plan(
            &transactions,
            &mut archives,
            &seiri,
            vault.as_ref(),
            &document.summary().mcp,
            owned_mcp,
            &id,
            changes.len(),
            &mut view,
        )?;
        if let Some(change) = mcp.change {
            changes.push(change);
        }
        view.managed_files = files.len();
        let state = codex_state::State {
            version: 1,
            agent: codex_state::Agent::Codex,
            profile: name.into(),
            transaction: id.clone(),
            undo_transaction: Some(id.clone()),
            mcp_released: mcp_released && mcp.ownership.is_none(),
            codex_identity: transactions
                .scope_identity()
                .ok_or(ActivationError::Unavailable)?,
            skill_root: transactions
                .skill_root_binding()
                .ok_or(ActivationError::Unavailable)?,
            files,
            mcp: mcp.ownership,
        };
        changes.push(FileChange {
            target: TargetFile::CodexState,
            expected: state_bytes,
            replacement: Some(
                serde_json::to_vec(&state).map_err(|_| ActivationError::Unavailable)?,
            ),
        });
        crate::file_transactions::validate_changes(&changes)?;
        Ok(CodexPlan {
            transactions,
            seiri,
            vault,
            profile: name.into(),
            profile_source: document.to_toml(),
            desired: sources,
            links,
            id,
            changes,
            names: document.summary().mcp.clone(),
            mcp_index,
        })
    })();
    match result {
        Ok(plan) => CodexDraft {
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
            CodexDraft { view, plan: None }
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

impl CodexPlan {
    pub fn apply(
        self,
        profiles: &ProfileStore,
        acknowledged: bool,
    ) -> Result<TransactionRecord, ActivationError> {
        acknowledge(acknowledged)?;
        self.revalidate(profiles, false)?;
        crate::file_transactions::guard_link_changes(&self.changes)?;
        for (name, link) in &self.links {
            if link.new {
                self.transactions
                    .write_snapshot(&self.id, name, &link.files)?;
            } else if snapshot_files(&self.seiri, &link.id, name, &mut 0)? != link.files {
                return Err(ActivationError::Conflict);
            }
        }
        self.transactions
            .apply_named(self.id, self.changes)
            .map_err(Into::into)
    }

    /// The reloaded profile, library files and MCP values must still match the plan.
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
        let actual =
            desired_agent_files_for(&document, &self.seiri, Scope::Global, AgentId::Codex, group)?;
        if actual.len() != self.desired.len()
            || actual.iter().any(|(key, item)| {
                self.desired
                    .get(key)
                    .is_none_or(|old| old.target != item.target || old.bytes != item.bytes)
            })
        {
            return Err(ActivationError::Conflict);
        }
        if let Some(index) = self.mcp_index {
            if !self.names.is_empty() {
                let planned = self.changes[index]
                    .replacement
                    .as_deref()
                    .ok_or(ActivationError::Conflict)?;
                let ending = codex_toml::scan(planned)
                    .map_err(|_| ActivationError::Conflict)?
                    .line_ending;
                let servers = McpLibrary::new(self.seiri.clone())
                    .resolve_codex_profile(&self.names, self.vault.as_ref())
                    .map_err(|_| ActivationError::McpUnavailable)?;
                let tables = codex_toml::render_block(&servers, ending)
                    .map_err(|_| ActivationError::Conflict)?;
                if !planned.ends_with(&tables[..]) {
                    return Err(ActivationError::Conflict);
                }
            }
        }
        Ok(())
    }
}

fn plan_links(
    store: &FileTransactions,
    seiri: &std::path::Path,
    desired: &mut DesiredFiles,
    old: &BTreeMap<String, codex_state::ManagedFile>,
    mode: SkillMode,
    id: &str,
    reads: &mut usize,
) -> Result<BTreeMap<String, LinkPlan>, ActivationError> {
    let skills: BTreeSet<_> = desired
        .values()
        .filter_map(|item| match &item.target {
            TargetFile::CodexSkill { name, .. } => Some(name.clone()),
            _ => None,
        })
        .collect();
    let mut links = BTreeMap::new();
    for name in skills {
        let target = TargetFile::CodexSkillLink { name: name.clone() };
        let link_key = key(&target)?;
        let managed_link = old.contains_key(&link_key);
        let managed_files = old
            .keys()
            .any(|path| path.starts_with(&format!("{link_key}/")));
        let existing = store.read(&target);
        let empty_copy_target = mode == SkillMode::Copy
            && !managed_link
            && !managed_files
            && existing.is_err()
            && store.codex_skill_dir_is_empty(&name);
        if !managed_link && !managed_files && !empty_copy_target && !matches!(existing, Ok(None)) {
            return Err(ActivationError::Conflict);
        }
        if !managed_link && (managed_files || mode == SkillMode::Copy) {
            continue;
        }
        let prefix = format!("{link_key}/");
        let keys: Vec<_> = desired
            .keys()
            .filter(|path| path.starts_with(&prefix))
            .cloned()
            .collect();
        let mut files: Vec<SkillFile> = Vec::new();
        for path in keys {
            if let Some(Desired {
                target: TargetFile::CodexSkill { components, .. },
                bytes,
            }) = desired.remove(&path)
            {
                files.push((components, bytes));
            }
        }
        if files.is_empty() {
            return Err(ActivationError::Unavailable);
        }
        files.sort();
        let mut link = LinkPlan {
            id: id.into(),
            files,
            new: true,
        };
        if managed_link {
            let current = String::from_utf8(existing?.ok_or(ActivationError::Conflict)?)
                .map_err(|_| ActivationError::Unavailable)?;
            if snapshot_files(seiri, &current, &name, reads)? == link.files {
                link.id = current;
                link.new = false;
            }
        }
        insert(desired, target, link.id.as_bytes().to_vec())?;
        links.insert(name, link);
    }
    Ok(links)
}

fn plan_files(
    store: &FileTransactions,
    mut desired: DesiredFiles,
    mut old: BTreeMap<String, codex_state::ManagedFile>,
    archives: &mut Archives<'_>,
    id: &str,
    view: &mut ActivationView,
) -> Result<(Vec<codex_state::ManagedFile>, Vec<FileChange>), ActivationError> {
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
        if let Some(file) = &managed {
            let expected =
                archives.side(&file.current.record, file.current.index, false, &target)?;
            if expected.is_none() || expected != current {
                return Err(ActivationError::Conflict);
            }
        }
        if target == TargetFile::CodexInstructions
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
            files.push(codex_state::ManagedFile {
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
                target: format!("Codex: {name}"),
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
