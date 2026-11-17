//! Project file activation ([ADR 0027]): copies into `<project>/.claude/`,
//! `CLAUDE.local.md`, `.claude/settings.local.json` and MCP servers in
//! `~/.claude.json` · `projects.<key>.mcpServers`.
use super::{
    acknowledge, desired_files, key, mcp, parse_state, plan_files, plan_settings, ActivationError,
    ActivationView, Archives, ChangeSummary, Draft, FilePlan, ManagedState, PreparedActivation,
};
use crate::{
    backup_crypto::Vault,
    file_transactions::{
        self, FileChange, FileTransactions, ProjectScope, TargetFile, TransactionError,
        TransactionRecord, PROJECT_FOLDERS,
    },
    mcp::NativeSecretStore,
    mcp_overlay::{claude_key, Scope as McpScope},
    profile_store::{unique_id, ProfileStore},
    profiles::Scope,
    project_store::ProjectStore,
    secret_scan,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Arc,
};

/// `project` is a registered project ID; the path comes from the project store.
pub fn prepare_project(
    projects: &ProjectStore,
    project: &str,
    seiri: &Path,
    claude: &Path,
    name: &str,
) -> Draft {
    prepare_project_with_vault(
        projects,
        project,
        seiri,
        claude,
        name,
        Arc::new(NativeSecretStore),
    )
}

/// `vault` resolves MCP secrets and holds the backup key for `~/.claude.json` sides.
pub fn prepare_project_with_vault(
    projects: &ProjectStore,
    project: &str,
    seiri: &Path,
    claude: &Path,
    name: &str,
    vault: Arc<dyn Vault>,
) -> Draft {
    let mut view = ActivationView::empty();
    let sessions = crate::session_detect::scan(claude);
    view.running_sessions = sessions.running;
    view.sessions_unverified = sessions.unverified;
    let mut details = Vec::new();
    let plan = plan(
        projects,
        project,
        seiri,
        claude,
        name,
        vault,
        &mut view,
        &mut details,
    );
    match plan {
        Ok(plan) => Draft {
            view,
            plan: Some(plan),
        },
        Err(error) => {
            view.changes.clear();
            view.settings.clear();
            view.mcp.clear();
            view.blockers.push(error.to_string());
            view.blockers.extend(details);
            Draft { view, plan: None }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn plan(
    projects: &ProjectStore,
    project: &str,
    seiri: &Path,
    claude: &Path,
    name: &str,
    vault: Arc<dyn Vault>,
    view: &mut ActivationView,
    details: &mut Vec<String>,
) -> Result<PreparedActivation, ActivationError> {
    let scope = scope(projects, project)?;
    let transactions =
        FileTransactions::open_project_with_keys(seiri, claude, scope.clone(), vault.clone())
            .map_err(project_error)?;
    view.recovery_required = transactions.has_pending()?;
    if view.recovery_required {
        return Err(ActivationError::RecoveryRequired);
    }
    let state_bytes = transactions.read(&TargetFile::ActivationState)?;
    let state = parse_state(state_bytes.as_deref())?;
    if let Some(state) = &state {
        view.active_profile = Some(state.profile.clone());
        view.undo_transaction = Some(state.transaction.clone());
    }
    let document = profiles(projects, project)?
        .load(name)
        .map_err(|_| ActivationError::Unavailable)?;
    let desired = desired_files(&document, seiri, Scope::Project)?;
    let mut secrets = BTreeSet::new();
    for file in desired.values() {
        if secret_scan::contains_secret(&file.bytes) {
            secrets.insert(item(&file.target));
        }
    }
    if !secrets.is_empty() {
        details.extend(secrets.into_iter().map(|item| {
            format!("{item} looks like it holds a secret. Seiri does not copy it into the project.")
        }));
        return Err(ActivationError::Secret);
    }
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
        if archives.state(&state.transaction)?.as_ref() != state_bytes.as_ref() {
            return Err(ActivationError::Conflict);
        }
        for file in state.files {
            old.insert(key(&file.target)?, file);
        }
    }
    // Team files: an existing item that Seiri does not own blocks the plan.
    let mut foreign = BTreeSet::new();
    for file in desired.values() {
        let Some(root) = item_root(&file.target)? else {
            continue;
        };
        let owned = old
            .keys()
            .any(|path| *path == root || path.starts_with(&format!("{root}/")));
        if !owned && transactions.project_item_exists(&file.target)? {
            foreign.insert(item(&file.target));
        }
    }
    if !foreign.is_empty() {
        details.extend(foreign.into_iter().map(|item| {
            format!("{item} already exists in the project and is not managed by Seiri.")
        }));
        return Err(ActivationError::ProjectItem);
    }
    let id = unique_id();
    let FilePlan {
        files,
        mut changes,
        sources,
    } = plan_files(&transactions, desired, old, &mut archives, &id, view, label)?;
    let settings = plan_settings(
        &transactions,
        &document,
        owned_settings.as_ref(),
        view,
        &mut changes,
        ".claude/settings.local.json",
    )?;
    let mcp_key = claude_key(
        scope
            .path
            .to_str()
            .ok_or(ActivationError::ProjectUnavailable)?,
    );
    let mcp = mcp::plan(
        &transactions,
        vault.as_ref(),
        seiri,
        &document.summary().mcp,
        McpScope::project(&mcp_key),
        owned_mcp,
        &mut archives,
        &id,
        view,
        &mut changes,
    )?;
    list_new_folders(&transactions, &changes, view)?;
    let keys: Vec<String> = view
        .settings
        .iter()
        .filter(|row| row.next.is_some())
        .map(|row| row.key.clone())
        .collect();
    let summary = document.summary();
    view.shadowing = crate::project_shadowing::warnings(
        claude,
        &scope.path,
        &crate::project_shadowing::ProjectItems {
            skills: &summary.skills,
            agents: &summary.agents,
            settings: &keys,
        },
    );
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
        links: BTreeMap::new(),
        mcp: mcp.resolved,
        vault,
        project: Some(scope),
    })
}

impl PreparedActivation {
    /// The project ID of a project plan; `None` for a global plan.
    pub fn project(&self) -> Option<&str> {
        self.project.as_ref().map(|scope| scope.id.as_str())
    }

    /// Applies a project plan. The registration and the folder ID are checked again
    /// under the transaction lock, and each file step checks the folder ID.
    pub fn apply_project(
        self,
        projects: &ProjectStore,
        seiri: &Path,
        claude: &Path,
        acknowledged: bool,
    ) -> Result<TransactionRecord, ActivationError> {
        acknowledge(acknowledged)?;
        let planned = self.project.clone().ok_or(ActivationError::Conflict)?;
        let document = profiles(projects, &planned.id)?
            .load(&self.profile)
            .map_err(|_| ActivationError::Conflict)?;
        let names: Vec<String> = self.mcp.keys().cloned().collect();
        if !names.is_empty() {
            mcp::check_os(McpScope::project(""), std::env::consts::OS)?;
        }
        if document.to_toml() != self.profile_source
            || !self.links.is_empty()
            || document.summary().mcp.iter().collect::<BTreeSet<_>>() != names.iter().collect()
            || mcp::resolve(seiri, &names, self.vault.as_ref())? != self.mcp
        {
            return Err(ActivationError::Conflict);
        }
        let desired = desired_files(&document, seiri, Scope::Project)
            .map_err(|_| ActivationError::Conflict)?;
        self.check_sources(&desired)?;
        if scope(projects, &planned.id)? != planned {
            return Err(ActivationError::Conflict);
        }
        let transactions = FileTransactions::open_project_with_keys(
            seiri,
            claude,
            planned.clone(),
            self.vault.clone(),
        )
        .map_err(project_error)?;
        transactions
            .apply_checked(self.id, self.changes, || {
                match projects.activation_scope(&planned.id) {
                    Ok(current) if current == planned => Ok(()),
                    _ => Err(TransactionError::Conflict),
                }
            })
            .map_err(Into::into)
    }
}

pub fn undo_project(
    projects: &ProjectStore,
    project: &str,
    seiri: &Path,
    claude: &Path,
    id: &str,
    acknowledged: bool,
) -> Result<TransactionRecord, ActivationError> {
    undo_project_with_vault(
        projects,
        project,
        seiri,
        claude,
        id,
        acknowledged,
        Arc::new(NativeSecretStore),
    )
}

pub fn undo_project_with_vault(
    projects: &ProjectStore,
    project: &str,
    seiri: &Path,
    claude: &Path,
    id: &str,
    acknowledged: bool,
    vault: Arc<dyn Vault>,
) -> Result<TransactionRecord, ActivationError> {
    acknowledge(acknowledged)?;
    let transactions =
        FileTransactions::open_project_with_keys(seiri, claude, scope(projects, project)?, vault)
            .map_err(project_error)?;
    let bytes = transactions.read(&TargetFile::ActivationState)?;
    let state = parse_state(bytes.as_deref())?.ok_or(ActivationError::Conflict)?;
    if state.transaction != id {
        return Err(ActivationError::Conflict);
    }
    transactions.undo(id).map_err(Into::into)
}

/// Recovery of a pending project record. The project store sits next to the Claude root.
pub(super) fn recover(
    seiri: &Path,
    claude: &Path,
    project: &str,
    vault: Arc<dyn Vault>,
) -> Result<(), ActivationError> {
    let home = claude.parent().ok_or(ActivationError::Unavailable)?;
    let projects = ProjectStore::new(seiri.to_owned(), home.to_owned());
    let scope = projects
        .activation_scope(project)
        .map_err(|_| ActivationError::RecoveryRequired)?;
    FileTransactions::open_project_with_keys(seiri, claude, scope, vault)
        .map_err(|_| ActivationError::RecoveryRequired)?
        .recover_legacy()
        .map(|_| ())
        .map_err(Into::into)
}

/// The active profile of one scope for display: `None` is the global scope.
pub fn active_profile(
    seiri: &Path,
    claude: &Path,
    project: Option<&str>,
) -> Result<Option<String>, ActivationError> {
    let bytes = match project {
        Some(id) => FileTransactions::project_state(seiri, claude, id)?,
        None => FileTransactions::open(seiri, claude)?.read(&TargetFile::ActivationState)?,
    };
    Ok(parse_state(bytes.as_deref())?.map(|state| state.profile))
}

/// The scope of a pending record: `Some(None)` is global, `Some(Some(id))` a project.
pub fn pending_scope(
    seiri: &Path,
    claude: &Path,
) -> Result<Option<Option<String>>, ActivationError> {
    let transactions = FileTransactions::open(seiri, claude)?;
    if !transactions.has_pending()? {
        return Ok(None);
    }
    Ok(Some(transactions.pending_project()?))
}

/// Lets Seiri forget a project activation that it cannot recover or undo, for example
/// after the folder moved, was deleted or became a link. Writes only below `~/.seiri`;
/// the files in the project stay and are unmanaged afterwards. Relink and removal of
/// the project are possible again.
pub fn release_project(
    seiri: &Path,
    claude: &Path,
    project: &str,
    acknowledged: bool,
) -> Result<(), ActivationError> {
    acknowledge(acknowledged)?;
    FileTransactions::release_project(seiri, claude, project).map_err(Into::into)
}

fn scope(projects: &ProjectStore, project: &str) -> Result<ProjectScope, ActivationError> {
    projects
        .activation_scope(project)
        .map_err(|_| ActivationError::ProjectUnavailable)
}

fn profiles(projects: &ProjectStore, project: &str) -> Result<ProfileStore, ActivationError> {
    projects
        .profiles(project)
        .map_err(|_| ActivationError::ProjectUnavailable)
}

fn project_error(error: TransactionError) -> ActivationError {
    match error {
        TransactionError::Conflict => ActivationError::ProjectUnavailable,
        error => error.into(),
    }
}

/// The key of the whole item: `skills/<name>` or the `.md` path; `None` for other targets.
fn item_root(target: &TargetFile) -> Result<Option<String>, ActivationError> {
    Ok(match target {
        TargetFile::Skill { name, .. } => Some(format!("skills/{name}")),
        TargetFile::Agent { .. } | TargetFile::Command { .. } => Some(key(target)?),
        _ => None,
    })
}

/// The item name for blockers; never file content.
fn item(target: &TargetFile) -> String {
    match target {
        TargetFile::Skill { name, .. } => format!("Skill {name}"),
        TargetFile::Agent { name } => format!("Subagent {name}"),
        TargetFile::Command { name } => format!("Command {name}"),
        TargetFile::Instructions => "The instructions".into(),
        _ => "A file".into(),
    }
}

fn label(target: &TargetFile) -> Result<String, ActivationError> {
    match target {
        TargetFile::Instructions => Ok("CLAUDE.local.md".into()),
        TargetFile::Agent { .. } | TargetFile::Command { .. } | TargetFile::Skill { .. } => {
            Ok(format!(".claude/{}", key(target)?))
        }
        _ => Err(ActivationError::Unavailable),
    }
}

/// Lists each project folder that the plan creates, before the file rows.
fn list_new_folders(
    transactions: &FileTransactions,
    changes: &[FileChange],
    view: &mut ActivationView,
) -> Result<(), ActivationError> {
    let mut needed = BTreeSet::new();
    for change in changes {
        if change.replacement.is_none() || change.expected == change.replacement {
            continue;
        }
        let folder = match change.target {
            TargetFile::Skill { .. } => ".claude/skills",
            TargetFile::Agent { .. } => ".claude/agents",
            TargetFile::Command { .. } => ".claude/commands",
            TargetFile::Settings => ".claude",
            _ => continue,
        };
        needed.insert(".claude");
        needed.insert(folder);
    }
    if needed.is_empty() {
        return Ok(());
    }
    let missing = transactions.missing_project_folders()?;
    let rows = PROJECT_FOLDERS
        .iter()
        .filter(|folder| needed.contains(*folder) && missing.contains(*folder))
        .map(|folder| ChangeSummary {
            target: format!("{folder}/"),
            action: "create folder",
        });
    view.changes.splice(0..0, rows);
    Ok(())
}
