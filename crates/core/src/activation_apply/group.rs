//! Mixed-target activation of a global profile (ADR 0037). The coordinator prepares one
//! plan per targeted agent with the per-agent planners under a single group id, validates
//! the whole profile for every participant before any mutation, and publishes all
//! participants through one recoverable group journal.
use super::{
    acknowledge, antigravity_profile, antigravity_state, codex_profile, codex_state,
    desired_agent_files_for, is_group_targets, parse_state, prepare_inner, ActivationError,
    ActivationView, PreparedActivation, SkillMode,
};
use crate::{
    backup_crypto::Vault,
    file_transactions::{
        self, apply_group, recover_group, release_group_pending, undo_group, AntigravityRoots,
        CodexProfileRoots, FileChange, FileTransactions, GroupMember, SkillRootBinding, TargetFile,
        TransactionRecord, UndoSource,
    },
    profile_store::{unique_id, ProfileStore},
    profiles::{AgentId, Scope},
};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::Arc,
};

/// One capture of every root a group can touch. The shipped ancestor non-overlap and
/// user-home exclusion checks run over all of them, and each participant is built from this
/// capture, so no participant can name a root that another participant does not share.
/// Roots of agents the profile does not target stay unused.
pub struct GroupRoots {
    claude: PathBuf,
    claude_identity: (u64, u64),
    codex: CodexProfileRoots,
    antigravity: AntigravityRoots,
}

impl GroupRoots {
    pub fn capture(
        seiri: &Path,
        claude: &Path,
        codex: &Path,
        agents: &Path,
        antigravity: &Path,
        home: &Path,
    ) -> Result<Self, ActivationError> {
        let codex_roots = CodexProfileRoots::capture(seiri, codex, agents, claude, home)?;
        let antigravity =
            AntigravityRoots::capture(seiri, antigravity, claude, codex, agents, home)?;
        Ok(Self {
            claude: claude.to_owned(),
            claude_identity: codex_roots.claude_identity(),
            codex: codex_roots,
            antigravity,
        })
    }
}

pub struct GroupDraft {
    pub view: ActivationView,
    pub plan: Option<GroupPlan>,
}

/// A bounded, single-use plan of every participant.
pub struct GroupPlan {
    id: String,
    seiri: PathBuf,
    claude_root: PathBuf,
    claude_identity: (u64, u64),
    claude: Option<PreparedActivation>,
    codex: Option<codex_profile::CodexPlan>,
    antigravity: Option<antigravity_profile::AntigravityPlan>,
}

/// Plans a profile that targets two or three agents. Nothing is written to an agent except
/// the empty Codex skill directory that the single-scope Codex preview also creates, and
/// that only after every other participant has planned successfully.
pub fn prepare_group_with_vault(
    profiles: &ProfileStore,
    seiri: &Path,
    roots: GroupRoots,
    name: &str,
    vault: Arc<dyn Vault>,
) -> GroupDraft {
    let mut view = ActivationView::empty();
    match plan_group(profiles, seiri, roots, name, vault, &mut view) {
        Ok(plan) => GroupDraft {
            view,
            plan: Some(plan),
        },
        Err(error) => {
            view.changes.clear();
            view.mcp.clear();
            if view.blockers.is_empty() {
                view.blockers.push(error.to_string());
            }
            GroupDraft { view, plan: None }
        }
    }
}

fn plan_group(
    profiles: &ProfileStore,
    seiri: &Path,
    roots: GroupRoots,
    name: &str,
    vault: Arc<dyn Vault>,
    view: &mut ActivationView,
) -> Result<GroupPlan, ActivationError> {
    let document = profiles
        .load(name)
        .map_err(|_| ActivationError::Unavailable)?;
    let targets = document.summary().targets.clone();
    if !is_group_targets(&targets) {
        return Err(ActivationError::Unsupported);
    }
    // Every participant validates the whole profile before any planner touches a scope.
    for agent in &targets {
        desired_agent_files_for(&document, seiri, Scope::Global, *agent, true)?;
    }
    let id = unique_id();
    let mut claude = None;
    let mut antigravity = None;
    let mut codex = None;
    if targets.contains(&AgentId::Claude) {
        let draft = prepare_inner(
            profiles,
            seiri,
            &roots.claude,
            name,
            SkillMode::Copy,
            vault.clone(),
            Some(&id),
        );
        absorb(view, draft.view)?;
        claude = Some(draft.plan.ok_or(ActivationError::Unavailable)?);
    }
    if targets.contains(&AgentId::Antigravity) {
        let draft = antigravity_profile::prepare_antigravity_inner(
            profiles,
            roots.antigravity,
            name,
            vault.clone(),
            Some(&id),
        );
        absorb(view, draft.view)?;
        antigravity = Some(draft.plan.ok_or(ActivationError::Unavailable)?);
    }
    if targets.contains(&AgentId::Codex) {
        let draft = codex_profile::prepare_codex_inner(
            profiles,
            roots.codex,
            name,
            SkillMode::Copy,
            vault,
            Some(&id),
        );
        absorb(view, draft.view)?;
        codex = Some(draft.plan.ok_or(ActivationError::Unavailable)?);
    }
    Ok(GroupPlan {
        id,
        seiri: seiri.to_owned(),
        claude_root: roots.claude,
        claude_identity: roots.claude_identity,
        claude,
        codex,
        antigravity,
    })
}

/// Merges one participant's preview into the group preview. A participant blocker blocks
/// the group and is reported as is.
fn absorb(view: &mut ActivationView, part: ActivationView) -> Result<(), ActivationError> {
    view.recovery_required |= part.recovery_required;
    view.mcp_release |= part.mcp_release;
    view.running_sessions += part.running_sessions;
    view.sessions_unverified |= part.sessions_unverified;
    view.managed_files += part.managed_files;
    view.changes.extend(part.changes);
    view.mcp.extend(part.mcp);
    view.shadowing.extend(part.shadowing);
    if part.blockers.is_empty() {
        return Ok(());
    }
    view.blockers.extend(part.blockers);
    Err(if view.recovery_required {
        ActivationError::RecoveryRequired
    } else {
        ActivationError::Unavailable
    })
}

impl GroupPlan {
    /// Revalidates every participant, then publishes the group under the shared lock. The
    /// plan is consumed; a retry needs a fresh plan.
    pub fn apply(
        self,
        profiles: &ProfileStore,
        acknowledged: bool,
    ) -> Result<TransactionRecord, ActivationError> {
        acknowledge(acknowledged)?;
        if let Some(plan) = &self.claude {
            plan.revalidate(profiles, &self.seiri, true)?;
        }
        if let Some(plan) = &self.antigravity {
            plan.revalidate(profiles, true)?;
        }
        if let Some(plan) = &self.codex {
            plan.revalidate(profiles, true)?;
        }
        let mut members = Vec::new();
        if let Some(plan) = self.claude {
            if plan.id != self.id || !plan.links.is_empty() {
                return Err(ActivationError::Conflict);
            }
            let store = FileTransactions::open_with_keys(
                &self.seiri,
                &self.claude_root,
                plan.vault.clone(),
            )?;
            if store.root_identity()? != self.claude_identity {
                return Err(ActivationError::Conflict);
            }
            file_transactions::guard_link_changes(&plan.changes)?;
            members.push(GroupMember::new(store, plan.changes));
        }
        if let Some(plan) = self.codex {
            if plan.id != self.id || !plan.links.is_empty() {
                return Err(ActivationError::Conflict);
            }
            file_transactions::guard_link_changes(&plan.changes)?;
            members.push(GroupMember::new(plan.transactions, plan.changes));
        }
        if let Some(plan) = self.antigravity {
            if plan.id != self.id {
                return Err(ActivationError::Conflict);
            }
            file_transactions::guard_link_changes(&plan.changes)?;
            members.push(
                GroupMember::new(plan.transactions, plan.changes)
                    .with_new_skills(plan.new_skills, Box::new(antigravity_profile::bind_skills)),
            );
        }
        apply_group(self.id, members).map_err(Into::into)
    }
}

/// Recovers a pending group under the shared lock: a completed group keeps its after
/// sides, an incomplete one is rolled back to its before sides. Any drift, mismatch or
/// unreadable pending state keeps the pointer and reports `RecoveryRequired`.
pub fn recover_group_with_vault(
    seiri: &Path,
    roots: GroupRoots,
    acknowledged: bool,
    vault: Arc<dyn Vault>,
) -> Result<(), ActivationError> {
    acknowledge(acknowledged)?;
    recover_group(open_stores(seiri, roots, vault)?)
        .map(|_| ())
        .map_err(Into::into)
}

/// Opens the scopes of every agent a group can touch, each under the shared vault.
pub(super) fn open_stores(
    seiri: &Path,
    roots: GroupRoots,
    vault: Arc<dyn Vault>,
) -> Result<Vec<FileTransactions>, ActivationError> {
    let claude = FileTransactions::open_with_keys(seiri, &roots.claude, vault.clone())?;
    if claude.root_identity()? != roots.claude_identity {
        return Err(ActivationError::RecoveryRequired);
    }
    Ok(vec![
        claude,
        FileTransactions::open_codex_profile_with_keys(roots.codex, vault.clone())?,
        FileTransactions::open_antigravity_with_keys(roots.antigravity, vault)?,
    ])
}

/// Resolves a pending group after a lost backup key (ADR 0037). It never reads or
/// changes a live config whose sides it cannot decrypt.
pub(super) fn release_group_pending_with_vault(
    seiri: &Path,
    roots: GroupRoots,
    vault: Arc<dyn Vault>,
) -> Result<(), ActivationError> {
    release_group_pending(open_stores(seiri, roots, vault)?).map_err(Into::into)
}

/// Undoes the completed group that every participant's active state names, as a new
/// backed-up group transaction (ADR 0037). Any scope whose live target differs from the
/// group's recorded after side blocks the undo before the first change.
pub fn undo_group_with_vault(
    seiri: &Path,
    roots: GroupRoots,
    acknowledged: bool,
    vault: Arc<dyn Vault>,
) -> Result<TransactionRecord, ActivationError> {
    acknowledge(acknowledged)?;
    let stores = open_stores(seiri, roots, vault)?;
    let id = active_group(&stores)?;
    let new_id = unique_id();
    let state_id = new_id.clone();
    undo_group(&id, stores, new_id, |sources| {
        sources
            .into_iter()
            .map(|source| reverse(source, &state_id))
            .collect()
    })
}

/// The one group record that the active states of the scopes name. Two different groups,
/// or none, are a conflict.
pub(super) fn active_group(stores: &[FileTransactions]) -> Result<String, ActivationError> {
    // `open_stores` returns the scopes in the order Claude, Codex, Antigravity.
    let [claude, codex, antigravity] = stores else {
        return Err(ActivationError::Unavailable);
    };
    let found = [
        (
            claude,
            parse_state(claude.read(&TargetFile::ActivationState)?.as_deref())?
                .map(|state| state.transaction),
        ),
        (
            codex,
            codex_state::parse(codex.read(&TargetFile::CodexState)?.as_deref())?
                .map(|state| state.transaction),
        ),
        (
            antigravity,
            antigravity_state::parse(antigravity.read(&TargetFile::AntigravityState)?.as_deref())?
                .map(|state| state.transaction),
        ),
    ];
    let mut ids = BTreeSet::new();
    for (store, id) in found {
        if let Some(id) = id.filter(|id| store.is_group_record(id)) {
            ids.insert(id);
        }
    }
    let mut ids = ids.into_iter();
    match (ids.next(), ids.next()) {
        (Some(id), None) => Ok(id),
        _ => Err(ActivationError::Conflict),
    }
}

/// The reversed changes of one participant. Every change expects the group's after side,
/// so the group transaction rejects any drift before it changes a target.
///
/// The MCP configs (Claude, Codex, Antigravity) are restored byte-level strict: the
/// single-scope server-level merge of a changed file cannot be validated for the whole
/// group before the first mutation, so any later edit of such a file is a conflict. The
/// Codex and Antigravity state entries follow their single-scope undo: the restored
/// state names the new record and keeps the previous record as the undo source.
fn reverse(source: UndoSource<'_>, new_id: &str) -> Result<Vec<FileChange>, ActivationError> {
    let UndoSource {
        store,
        scope,
        skill_root,
        changes,
        ..
    } = source;
    let mut reversed = Vec::with_capacity(changes.len());
    for mut change in changes {
        let before = change.expected.take();
        let after = change.replacement.take();
        let replacement = match &change.target {
            TargetFile::CodexState => codex_previous(before.as_deref(), scope, skill_root, new_id)?,
            TargetFile::AntigravityState => {
                antigravity_previous(store, before.as_deref(), after.as_deref(), scope, new_id)?
            }
            _ => before,
        };
        reversed.push(FileChange {
            target: change.target.clone(),
            expected: after,
            replacement,
        });
    }
    Ok(reversed)
}

fn codex_previous(
    before: Option<&[u8]>,
    scope: Option<(u64, u64)>,
    skill_root: Option<SkillRootBinding>,
    new_id: &str,
) -> Result<Option<Vec<u8>>, ActivationError> {
    let Some(mut previous) = codex_state::parse(before)? else {
        return Ok(None);
    };
    if previous.undo_transaction.is_none() {
        previous.undo_transaction = Some(previous.transaction.clone());
    }
    previous.transaction = new_id.to_owned();
    previous.codex_identity = scope.ok_or(ActivationError::Unavailable)?;
    previous.skill_root = skill_root.ok_or(ActivationError::Unavailable)?;
    serde_json::to_vec(&previous)
        .map(Some)
        .map_err(|_| ActivationError::Unavailable)
}

fn antigravity_previous(
    store: &FileTransactions,
    before: Option<&[u8]>,
    after: Option<&[u8]>,
    scope: Option<(u64, u64)>,
    new_id: &str,
) -> Result<Option<Vec<u8>>, ActivationError> {
    let current = antigravity_state::parse(after)?.ok_or(ActivationError::Conflict)?;
    let mut previous = antigravity_state::parse(before)?;
    // Like the single-scope undo: the restored state may only own skill folders that
    // still have their recorded identity; otherwise nothing is written.
    if let Some(state) = &previous {
        store
            .bind_antigravity_skills(&state.skills)
            .map_err(|_| ActivationError::Conflict)?;
    }
    if previous.is_none() && !current.skills.is_empty() {
        previous = Some(antigravity_state::State {
            version: 1,
            directory_only: true,
            skills: current.skills.clone(),
            agent: antigravity_state::Agent::Antigravity,
            profile: current.profile.clone(),
            transaction: new_id.to_owned(),
            undo_transaction: None,
            mcp_released: current.mcp_released,
            antigravity_identity: current.antigravity_identity,
            files: Vec::new(),
            mcp: None,
        });
    }
    let Some(mut previous) = previous else {
        return Ok(None);
    };
    // `skills` is a name-keyed map, so merging cannot create duplicate entries.
    previous.skills.extend(current.skills.clone());
    if previous.undo_transaction.is_none() {
        previous.undo_transaction = Some(previous.transaction.clone());
    }
    previous.transaction = new_id.to_owned();
    previous.antigravity_identity = scope.ok_or(ActivationError::Unavailable)?;
    serde_json::to_vec(&previous)
        .map(Some)
        .map_err(|_| ActivationError::Unavailable)
}
