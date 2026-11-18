//! Mixed-target activation of a global profile (ADR 0037). The coordinator prepares one
//! plan per targeted agent with the per-agent planners under a single group id, validates
//! the whole profile for every participant before any mutation, and publishes all
//! participants through one recoverable group journal.
use super::{
    acknowledge, antigravity_profile, codex_profile, desired_agent_files_for, is_group_targets,
    prepare_inner, ActivationError, ActivationView, PreparedActivation, SkillMode,
};
use crate::{
    backup_crypto::Vault,
    file_transactions::{
        self, apply_group, recover_group, AntigravityRoots, CodexProfileRoots, FileTransactions,
        GroupMember, TransactionRecord,
    },
    profile_store::{unique_id, ProfileStore},
    profiles::{AgentId, Scope},
};
use std::{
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
    let claude = FileTransactions::open_with_keys(seiri, &roots.claude, vault.clone())?;
    if claude.root_identity()? != roots.claude_identity {
        return Err(ActivationError::RecoveryRequired);
    }
    let stores = vec![
        claude,
        FileTransactions::open_codex_profile_with_keys(roots.codex, vault.clone())?,
        FileTransactions::open_antigravity_with_keys(roots.antigravity, vault)?,
    ];
    recover_group(stores).map(|_| ()).map_err(Into::into)
}
