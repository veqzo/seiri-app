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
mod group;
mod group_status;
mod mcp;
mod project;
mod release;
pub use codex_profile::{prepare_codex_with_vault, CodexDraft, CodexPlan};
pub use codex_state::{recover_codex_with_vault, release_codex_mcp_with_vault};
pub use codex_undo::undo_codex_with_vault;
pub use group::{
    prepare_group_with_vault, recover_group_with_vault, undo_group_with_vault, GroupDraft,
    GroupPlan, GroupRoots,
};
pub use group_status::{group_status_with_vault, GroupStatus};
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ActivationError {
    Expired,
    Unsupported,
    InstructionSections,
    SettingsKey,
    SettingsFile,
    Unavailable,
    Conflict,
    SkillFolderExists,
    SkillLinkUnavailable,
    SkillLinkRecovery,
    Limit,
    Acknowledge,
    RecoveryRequired,
    McpUnavailable,
    McpFile,
    Keyring,
    ProjectUnavailable,
    ProjectItem,
    ProjectMcpOs,
    ProjectMcpMember,
    ProjectMcpAmbiguous,
    Secret,
    AntigravityUnsupported,
    AntigravityMcpFile,
    /// The active state was written by a mixed activation; its group record cannot be
    /// read as one agent's record, so planning over it is refused.
    GroupState,
    /// A mixed-target activation is pending and blocks the single-agent scopes.
    GroupPending,
}
impl std::fmt::Display for ActivationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Expired => "This activation preview expired or was already used. Refresh the preview before trying again.",
            Self::Unsupported => "Activation supports global Claude file profiles only. Remove tool rules, unsupported filenames and empty-only skill directories before retrying.",
            Self::InstructionSections => "The instruction file has invalid or ambiguous section markers, or the existing CLAUDE.md or AGENTS.md contains Seiri section markers or is not valid UTF-8. Fix the markers, then refresh the preview.",
            Self::SettingsKey => "Claude settings in a profile may set only model, outputStyle and language (non-empty text up to 128 characters) and alwaysThinkingEnabled (true or false). Remove other settings keys before retrying.",
            Self::SettingsFile => "~/.claude/settings.json cannot be changed safely. It must be a plain file with a strict JSON object, unique top-level keys and at most 256 KiB. Fix the file, then refresh the preview.",
            Self::Unavailable => "Activation data is unavailable or unsafe. Check local files and backups, then refresh the preview.",
            Self::Conflict => "The profile, library, active state or managed files changed. Refresh the preview before trying again.",
            Self::SkillFolderExists => "A skill folder with the name of a selected skill already exists in the Antigravity skills folder, and Seiri does not manage it. Move or rename that folder, or remove the skill from the profile, then refresh the preview.",
            Self::SkillLinkUnavailable => "Changes to existing skill links are temporarily unavailable. New skills use copies; existing links remain unchanged.",
            Self::SkillLinkRecovery => "This pending activation contains a skill link change that cannot currently be recovered safely. Its files and backup remain in place.",
            Self::Limit => "Activation exceeds its file, snapshot or archive limit. Reduce the profile contents before retrying.",
            Self::Acknowledge => "Confirm that Claude Code sessions and external editing have stopped before changing files.",
            Self::RecoveryRequired => "A pending activation needs recovery before another change can run.",
            Self::McpUnavailable => "An MCP server of the profile cannot be resolved. Check that it exists in the library and that its secrets are in the OS keyring, then refresh the preview.",
            Self::McpFile => "~/.claude.json cannot be changed safely. It must be a plain file with a strict JSON object, unique keys, an object mcpServers and at most 1 MiB. Fix the file, then refresh the preview.",
            Self::Keyring => "The OS keyring is locked or unavailable, or the backup key is missing. Unlock the keyring and try again. If the backup key is lost, release MCP ownership.",
            Self::ProjectUnavailable => "The project folder is not registered, was moved, or is no longer a plain folder. Relink the project, then refresh the preview.",
            Self::ProjectItem => "A selected skill, subagent or command already exists in the project, and Seiri does not own it. Seiri never takes over project files. Remove the item from the profile or rename it in the library.",
            Self::ProjectMcpOs => "Project MCP servers are supported on Windows only for now. Remove the MCP servers from the project profile before retrying.",
            Self::ProjectMcpMember => "Claude Code has no entry for this project in ~/.claude.json. Open the project once in Claude Code, then refresh the preview.",
            Self::ProjectMcpAmbiguous => "More than one project entry in ~/.claude.json matches this project folder. Remove the duplicates in Claude Code, then refresh the preview.",
            Self::Secret => "Content that Seiri would copy into the project looks like a private key or an access token. Remove the secret from the library item before retrying.",
            Self::AntigravityUnsupported => "Antigravity activation supports a global profile that targets only Antigravity, without tool rules, settings, subagents or commands. Change the profile, then refresh the preview.",
            Self::GroupState => "The active setup of this agent came from a mixed-target activation. A new activation can replace it, but undoing one agent alone is not available. Undo the whole group instead; the files and the group backup stay unchanged.",
            Self::GroupPending => "A mixed-target activation is pending. Recover the whole group first; recovering one agent alone is not available. The files and the group backup stay unchanged.",
            Self::AntigravityMcpFile => "Antigravity mcp_config.json cannot be changed safely. It must be a plain file with a strict JSON object, unique keys, an object mcpServers and at most 1 MiB. Fix the file, then refresh the preview.",
        })
    }
}

#[derive(Default)]
pub struct PlanCache {
    cached: Option<CachedPlan>,
    codex_cached: Option<CachedCodexPlan>,
    antigravity_cached: Option<CachedAntigravityPlan>,
    group_cached: Option<CachedGroupPlan>,
}
struct CachedGroupPlan {
    token: String,
    created: std::time::Instant,
    plan: GroupPlan,
}
struct CachedAntigravityPlan {
    token: String,
    created: std::time::Instant,
    plan: AntigravityPlan,
}
struct CachedCodexPlan {
    token: String,
    created: std::time::Instant,
    plan: CodexPlan,
}
struct CachedPlan {
    token: String,
    created: std::time::Instant,
    plan: PreparedActivation,
}
#[derive(Serialize)]
pub struct PreparedView {
    #[serde(flatten)]
    pub view: ActivationView,
    pub token: Option<String>,
}
/// The project preview has the shape of the global one (`profile`, `rows`,
/// `toolRulesDeferred`, `activation`) so that one view renders both. Project
/// plans have no per-file comparison rows; the plan carries every change.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectPreview {
    pub profile: String,
    pub rows: Vec<crate::activation::PreviewRow>,
    pub tool_rules_deferred: bool,
    pub activation: PreparedView,
}
impl ProjectPreview {
    pub fn new(profile: &str, activation: PreparedView) -> Self {
        Self {
            profile: profile.into(),
            rows: Vec::new(),
            tool_rules_deferred: false,
            activation,
        }
    }
}
impl PlanCache {
    pub fn invalidate(&mut self) {
        self.cached = None;
        self.codex_cached = None;
        self.antigravity_cached = None;
        self.group_cached = None;
    }
    pub fn replace_group(&mut self, draft: GroupDraft) -> Result<PreparedView, ActivationError> {
        self.invalidate();
        let token = if let Some(plan) = draft.plan {
            let mut bytes = [0u8; 16];
            getrandom::fill(&mut bytes).map_err(|_| ActivationError::Unavailable)?;
            let token: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
            self.group_cached = Some(CachedGroupPlan {
                token: token.clone(),
                created: std::time::Instant::now(),
                plan,
            });
            Some(token)
        } else {
            None
        };
        Ok(PreparedView {
            view: draft.view,
            token,
        })
    }
    pub fn take_group(&mut self, token: &str) -> Result<GroupPlan, ActivationError> {
        let cached = self.group_cached.take().ok_or(ActivationError::Expired)?;
        if token != cached.token || cached.created.elapsed() > std::time::Duration::from_secs(300) {
            return Err(ActivationError::Expired);
        }
        Ok(cached.plan)
    }
    pub fn replace_antigravity(
        &mut self,
        draft: AntigravityDraft,
    ) -> Result<PreparedView, ActivationError> {
        self.invalidate();
        let token = if let Some(plan) = draft.plan {
            let mut bytes = [0u8; 16];
            getrandom::fill(&mut bytes).map_err(|_| ActivationError::Unavailable)?;
            let token: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
            self.antigravity_cached = Some(CachedAntigravityPlan {
                token: token.clone(),
                created: std::time::Instant::now(),
                plan,
            });
            Some(token)
        } else {
            None
        };
        Ok(PreparedView {
            view: draft.view,
            token,
        })
    }
    pub fn take_antigravity(&mut self, token: &str) -> Result<AntigravityPlan, ActivationError> {
        let cached = self
            .antigravity_cached
            .take()
            .ok_or(ActivationError::Expired)?;
        if token != cached.token || cached.created.elapsed() > std::time::Duration::from_secs(300) {
            return Err(ActivationError::Expired);
        }
        Ok(cached.plan)
    }
    pub fn replace_codex(&mut self, draft: CodexDraft) -> Result<PreparedView, ActivationError> {
        self.invalidate();
        let token = if let Some(plan) = draft.plan {
            let mut bytes = [0u8; 16];
            getrandom::fill(&mut bytes).map_err(|_| ActivationError::Unavailable)?;
            let token: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
            self.codex_cached = Some(CachedCodexPlan {
                token: token.clone(),
                created: std::time::Instant::now(),
                plan,
            });
            Some(token)
        } else {
            None
        };
        Ok(PreparedView {
            view: draft.view,
            token,
        })
    }
    pub fn take_codex(&mut self, token: &str) -> Result<CodexPlan, ActivationError> {
        let cached = self.codex_cached.take().ok_or(ActivationError::Expired)?;
        if token != cached.token || cached.created.elapsed() > std::time::Duration::from_secs(300) {
            return Err(ActivationError::Expired);
        }
        Ok(cached.plan)
    }
    pub fn replace(&mut self, draft: Draft) -> Result<PreparedView, ActivationError> {
        self.invalidate();
        let token = if let Some(plan) = draft.plan {
            let mut bytes = [0u8; 16];
            getrandom::fill(&mut bytes).map_err(|_| ActivationError::Unavailable)?;
            let token: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
            self.cached = Some(CachedPlan {
                token: token.clone(),
                created: std::time::Instant::now(),
                plan,
            });
            Some(token)
        } else {
            None
        };
        Ok(PreparedView {
            view: draft.view,
            token,
        })
    }
    pub fn take(&mut self, token: &str) -> Result<PreparedActivation, ActivationError> {
        self.take_at(token, std::time::Instant::now())
    }
    fn take_at(
        &mut self,
        token: &str,
        now: std::time::Instant,
    ) -> Result<PreparedActivation, ActivationError> {
        let cached = self.cached.take().ok_or(ActivationError::Expired)?;
        if token != cached.token
            || now.saturating_duration_since(cached.created) > std::time::Duration::from_secs(300)
        {
            return Err(ActivationError::Expired);
        }
        Ok(cached.plan)
    }
}
impl std::error::Error for ActivationError {}
impl From<TransactionError> for ActivationError {
    fn from(error: TransactionError) -> Self {
        match error {
            TransactionError::Conflict => Self::Conflict,
            TransactionError::SkillLinkUnavailable => Self::SkillLinkUnavailable,
            TransactionError::SkillLinkRecovery => Self::SkillLinkRecovery,
            TransactionError::Limit => Self::Limit,
            TransactionError::RecoveryRequired => Self::RecoveryRequired,
            TransactionError::Keyring => Self::Keyring,
            _ => Self::Unavailable,
        }
    }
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

fn desired_files(
    document: &ProfileDocument,
    seiri: &Path,
    scope: Scope,
) -> Result<DesiredFiles, ActivationError> {
    desired_agent_files(document, seiri, scope, AgentId::Claude)
}

/// The user-facing gate: the profile targets exactly this one agent.
fn desired_agent_files(
    document: &ProfileDocument,
    seiri: &Path,
    scope: Scope,
    agent: AgentId,
) -> Result<DesiredFiles, ActivationError> {
    desired_agent_files_for(document, seiri, scope, agent, false)
}

/// Two or three distinct targets, the only shape a group accepts (ADR 0037).
fn is_group_targets(targets: &[AgentId]) -> bool {
    (2..=3).contains(&targets.len())
        && targets
            .iter()
            .enumerate()
            .all(|(index, target)| !targets[..index].contains(target))
}

/// `group` swaps the single-target check for the group check and additionally blocks
/// subagents, commands and settings for every participant. Everything else is shared.
fn desired_agent_files_for(
    document: &ProfileDocument,
    seiri: &Path,
    scope: Scope,
    agent: AgentId,
    group: bool,
) -> Result<DesiredFiles, ActivationError> {
    let profile = document.summary();
    let unsupported = if agent == AgentId::Antigravity {
        ActivationError::AntigravityUnsupported
    } else {
        ActivationError::Unsupported
    };
    let targeted = if group {
        scope == Scope::Global
            && is_group_targets(&profile.targets)
            && profile.targets.contains(&agent)
    } else {
        profile.targets == [agent]
    };
    if profile.scope != scope || !targeted || document.has_tool_rules() {
        return Err(unsupported);
    }
    if (group || agent != AgentId::Claude)
        && (!profile.agents.is_empty()
            || !profile.commands.is_empty()
            || document
                .settings_table()
                .is_some_and(|table| !table.is_empty()))
    {
        return Err(unsupported);
    }
    if profile.skills.len()
        + profile.agents.len()
        + profile.commands.len()
        + usize::from(profile.instructions.is_some())
        > 512
    {
        return Err(ActivationError::Limit);
    }
    let root = safe_fs::open_root(&seiri.join("library"));
    let mut budget = Budget::default();
    let mut desired = BTreeMap::new();
    for (kind, names, folder) in [
        (Kind::Skill, &profile.skills, "skills"),
        (Kind::Agent, &profile.agents, "agents"),
        (Kind::Command, &profile.commands, "commands"),
    ] {
        for name in names {
            let source = if kind == Kind::Skill {
                format!("{folder}/{name}")
            } else {
                format!("{folder}/{name}.md")
            };
            let files = activation::snapshot(&root, Path::new(&source), kind, &mut budget)
                .map_err(|_| ActivationError::Unavailable)?;
            for (path, bytes) in &files {
                if bytes.is_none()
                    && !files
                        .iter()
                        .any(|(file, bytes)| bytes.is_some() && file.starts_with(path))
                {
                    return Err(ActivationError::Unsupported);
                }
            }
            for (path, bytes) in files {
                let Some(bytes) = bytes else {
                    continue;
                };
                let target = match kind {
                    Kind::Skill => {
                        let name = name.clone();
                        let components = path
                            .iter()
                            .map(|part| {
                                part.to_str()
                                    .ok_or(ActivationError::Unsupported)
                                    .map(str::to_owned)
                            })
                            .collect::<Result<_, _>>()?;
                        match agent {
                            AgentId::Codex => TargetFile::CodexSkill { name, components },
                            AgentId::Antigravity => {
                                TargetFile::AntigravitySkill { name, components }
                            }
                            AgentId::Claude => TargetFile::Skill { name, components },
                        }
                    }
                    Kind::Agent => TargetFile::Agent { name: name.clone() },
                    _ => TargetFile::Command { name: name.clone() },
                };
                insert(&mut desired, target, bytes)?;
            }
        }
    }
    if let Some(name) = &profile.instructions {
        let files = activation::snapshot(
            &root,
            &Path::new("instructions").join(format!("{name}.md")),
            Kind::Instructions,
            &mut budget,
        )
        .map_err(|_| ActivationError::Unavailable)?;
        let source = files
            .into_iter()
            .next()
            .and_then(|(_, bytes)| bytes)
            .ok_or(ActivationError::Unavailable)?;
        let rendered = crate::instruction_sections::render(&source, agent)
            .map_err(|_| ActivationError::InstructionSections)?;
        insert(
            &mut desired,
            match agent {
                AgentId::Codex => TargetFile::CodexInstructions,
                AgentId::Antigravity => TargetFile::AntigravityInstructions,
                AgentId::Claude => TargetFile::Instructions,
            },
            rendered,
        )?;
    }
    Ok(desired)
}
/// Resolves Seiri skill links for the preview. Other entries resolve to `None`.
pub(crate) struct SkillLinks(Option<FileTransactions>);
impl SkillLinks {
    pub(crate) fn new(seiri: &Path, claude: &Path) -> Self {
        Self(FileTransactions::open(seiri, claude).ok())
    }
    /// The snapshot id when `skills/<name>` is a Seiri link.
    pub(crate) fn snapshot(&self, name: &str) -> Option<String> {
        let bytes = self
            .0
            .as_ref()?
            .read(&TargetFile::SkillLink { name: name.into() })
            .ok()??;
        String::from_utf8(bytes).ok()
    }
}

/// Chooses link or copy per selected skill and folds linked skills into one entry.
/// The mode is sticky: a managed skill keeps its form until it leaves the profile.
fn plan_links(
    transactions: &FileTransactions,
    seiri: &Path,
    desired: &mut DesiredFiles,
    old: &BTreeMap<String, ManagedFile>,
    mode: SkillMode,
    id: &str,
    reads: &mut usize,
) -> Result<BTreeMap<String, LinkPlan>, ActivationError> {
    let mode = effective_skill_mode(mode, cfg!(windows));
    let skills: BTreeSet<String> = desired
        .values()
        .filter_map(|file| match &file.target {
            TargetFile::Skill { name, .. } => Some(name.clone()),
            _ => None,
        })
        .collect();
    let mut links = BTreeMap::new();
    for name in skills {
        let target = TargetFile::SkillLink { name: name.clone() };
        let link_key = key(&target)?;
        let managed_link = old.contains_key(&link_key);
        let managed_files = old
            .keys()
            .any(|path| path.starts_with(&format!("{link_key}/")));
        let linked = if managed_link {
            true
        } else {
            // A foreign folder or file at the path reads as a conflict: copy instead.
            mode == SkillMode::Link
                && !managed_files
                && matches!(transactions.read(&target), Ok(None))
        };
        if !linked {
            continue;
        }
        let files = fold_link(desired, &name, id)?;
        let mut plan = LinkPlan {
            id: id.to_owned(),
            files,
            new: true,
        };
        if managed_link {
            let current = transactions
                .read(&target)?
                .ok_or(ActivationError::Conflict)?;
            let current = String::from_utf8(current).map_err(|_| ActivationError::Unavailable)?;
            if snapshot_files(seiri, &current, &name, reads)? == plan.files {
                plan.id = current;
                plan.new = false;
                desired.remove(&link_key);
                insert(desired, target, plan.id.as_bytes().to_vec())?;
            }
        }
        links.insert(name, plan);
    }
    Ok(links)
}

/// Replaces the copied files of `name` with one link entry; returns the files, sorted.
fn fold_link(
    desired: &mut DesiredFiles,
    name: &str,
    id: &str,
) -> Result<Vec<SkillFile>, ActivationError> {
    let target = TargetFile::SkillLink { name: name.into() };
    let link_key = key(&target)?;
    let prefix = format!("{link_key}/");
    let keys: Vec<String> = desired
        .keys()
        .filter(|path| path.starts_with(&prefix))
        .cloned()
        .collect();
    let mut files = Vec::new();
    for path in keys {
        if let Some(Desired {
            target: TargetFile::Skill { components, .. },
            bytes,
        }) = desired.remove(&path)
        {
            files.push((components, bytes));
        }
    }
    desired.remove(&link_key);
    if files.is_empty() {
        return Err(ActivationError::Unavailable);
    }
    files.sort();
    insert(desired, target, id.as_bytes().to_vec())?;
    Ok(files)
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

#[cfg(test)]
mod cache_tests {
    use super::*;

    #[test]
    fn blocked_link_errors_explain_the_temporary_restriction() {
        let change = ActivationError::from(TransactionError::SkillLinkUnavailable).to_string();
        assert!(change.contains("temporarily unavailable"));
        assert!(change.contains("copies"));
        let recovery = ActivationError::from(TransactionError::SkillLinkRecovery).to_string();
        assert!(recovery.contains("pending activation"));
        assert!(recovery.contains("backup remain in place"));
    }

    #[test]
    fn previews_allow_unchanged_managed_links_and_gate_mutations_for_both_agents() {
        for target in [
            TargetFile::SkillLink {
                name: "demo".into(),
            },
            TargetFile::CodexSkillLink {
                name: "demo".into(),
            },
        ] {
            let current = Some(b"1-2-3".to_vec());
            let unchanged = FileChange {
                target: target.clone(),
                expected: current.clone(),
                replacement: current.clone(),
            };
            assert!(ensure_preview_links(&[unchanged]).is_ok());
            for replacement in [None, Some(b"4-5-6".to_vec())] {
                let change = FileChange {
                    target: target.clone(),
                    expected: current.clone(),
                    replacement,
                };
                assert!(ensure_preview_links(&[change]).is_ok());
            }
        }
    }

    #[test]
    fn all_platforms_use_copy_even_for_explicit_link_mode() {
        assert_eq!(effective_skill_mode(SkillMode::Link, true), SkillMode::Copy);
        assert_eq!(effective_skill_mode(SkillMode::Copy, true), SkillMode::Copy);
        assert_eq!(
            effective_skill_mode(SkillMode::Link, false),
            SkillMode::Copy
        );
    }
    fn draft() -> Draft {
        Draft {
            view: ActivationView::empty(),
            plan: Some(PreparedActivation {
                profile: "test".into(),
                profile_source: String::new(),
                id: unique_id(),
                changes: vec![],
                sources: BTreeMap::new(),
                links: BTreeMap::new(),
                mcp: BTreeMap::new(),
                vault: Arc::new(NativeSecretStore),
                project: None,
            }),
        }
    }
    #[test]
    fn tokens_are_random_single_use_and_refresh_replaces_the_old_plan() {
        let mut cache = PlanCache::default();
        let first = cache.replace(draft()).unwrap().token.unwrap();
        assert_eq!(first.len(), 32);
        assert!(first.bytes().all(|c| c.is_ascii_hexdigit()));
        assert!(cache.take(&first).is_ok());
        assert_eq!(cache.take(&first).err(), Some(ActivationError::Expired));
        let old = cache.replace(draft()).unwrap().token.unwrap();
        let new = cache.replace(draft()).unwrap().token.unwrap();
        assert_ne!(old, new);
        assert_eq!(cache.take(&old).err(), Some(ActivationError::Expired));
        assert_eq!(cache.take(&new).err(), Some(ActivationError::Expired));
    }
    #[test]
    fn expired_or_invalidated_plans_cannot_be_used() {
        let mut cache = PlanCache::default();
        let token = cache.replace(draft()).unwrap().token.unwrap();
        assert_eq!(
            cache
                .take_at(
                    &token,
                    std::time::Instant::now() + std::time::Duration::from_secs(301)
                )
                .err(),
            Some(ActivationError::Expired)
        );
        let token = cache.replace(draft()).unwrap().token.unwrap();
        cache.invalidate();
        assert_eq!(cache.take(&token).err(), Some(ActivationError::Expired));
    }
}
