//! Recoverable file-only transactions. No IPC or process access. The only keyring
//! use is the backup key for encrypted agent-config sides (ADRs 0026 and 0030).
use crate::{
    backup_crypto::Vault,
    profile_store::{unique_id, validate_name},
    safe_fs,
    skill_link::{self, LinkState},
};
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, OpenOptions};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
use zeroize::Zeroizing;

const MAX_FILES: usize = 4096;
const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_MANIFEST: usize = 2 * 1024 * 1024;
const PENDING: &str = "activation-pending.json";
/// Record marker of an MCP release; such a record is never undone (ADR 0026).
const RELEASED: &str = "mcp-released";
/// Record marker of a project release: a pending record that was given up, never undone
/// and never recovered (ADR 0027).
const PROJECT_RELEASED: &str = "released";

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum TargetFile {
    ActivationState,
    Instructions,
    Agent {
        name: String,
    },
    Command {
        name: String,
    },
    Skill {
        name: String,
        components: Vec<String>,
    },
    /// `skills/<name>` as a Seiri link to a snapshot. Entry bytes are the snapshot id.
    SkillLink {
        name: String,
    },
    /// `settings.json`; only allowlisted top-level keys change (ADR 0025).
    Settings,
    /// `~/.claude.json` next to the Claude root; only `mcpServers` members change.
    /// Both backup sides are encrypted (ADR 0026).
    McpConfig,
    /// Fixed Codex `config.toml`; encrypted BK2 sides (ADR 0030).
    CodexMcpConfig,
    CodexState,
    CodexInstructions,
    CodexSkill {
        name: String,
        components: Vec<String>,
    },
    CodexSkillLink {
        name: String,
    },
    /// Fixed Antigravity `mcp_config.json`; encrypted BK2 sides (ADR 0034).
    AntigravityMcpConfig,
    AntigravityState,
    AntigravityInstructions,
    AntigravitySkill {
        name: String,
        components: Vec<String>,
    },
}
impl TargetFile {
    pub(crate) fn is_claude_file(&self) -> bool {
        matches!(
            self,
            Self::Instructions | Self::Agent { .. } | Self::Command { .. } | Self::Skill { .. }
        )
    }

    pub(crate) fn path(&self) -> Result<PathBuf, TransactionError> {
        let named = |folder: &str, name: &str| {
            validate_name(name).map_err(|_| TransactionError::Invalid)?;
            Ok(Path::new(folder).join(format!("{name}.md")))
        };
        let path = match self {
            Self::CodexMcpConfig => return Ok(PathBuf::from("config.toml")),
            Self::AntigravityMcpConfig => return Ok(PathBuf::from("mcp_config.json")),
            Self::CodexState => return Ok(PathBuf::from("codex-activation-state.json")),
            Self::CodexInstructions | Self::AntigravityInstructions => {
                return Ok(PathBuf::from("AGENTS.md"))
            }
            Self::AntigravityState => {
                return Ok(PathBuf::from("antigravity-activation-state.json"))
            }
            Self::McpConfig => return Ok(PathBuf::from(".claude.json")),
            Self::ActivationState => PathBuf::from("activation-state.json"),
            Self::Instructions => PathBuf::from("CLAUDE.md"),
            Self::Settings => PathBuf::from("settings.json"),
            Self::Agent { name } => named("agents", name)?,
            Self::Command { name } => named("commands", name)?,
            Self::SkillLink { name } | Self::CodexSkillLink { name } => {
                validate_name(name).map_err(|_| TransactionError::Invalid)?;
                Path::new("skills").join(name)
            }
            Self::Skill { name, components }
            | Self::CodexSkill { name, components }
            | Self::AntigravitySkill { name, components } => {
                validate_name(name).map_err(|_| TransactionError::Invalid)?;
                if components.is_empty() || components.len() > 8 {
                    return Err(TransactionError::Invalid);
                }
                let mut path = Path::new("skills").join(name);
                for component in components {
                    if !portable(component) {
                        return Err(TransactionError::Invalid);
                    }
                    path.push(component);
                }
                path
            }
        };
        if path
            .components()
            .any(|part| !part.as_os_str().to_str().is_some_and(portable))
        {
            return Err(TransactionError::Invalid);
        }
        Ok(path)
    }
    fn encrypted(&self) -> bool {
        matches!(
            self,
            Self::McpConfig | Self::CodexMcpConfig | Self::AntigravityMcpConfig
        )
    }
    fn limit(&self) -> usize {
        match self {
            Self::ActivationState | Self::CodexState | Self::AntigravityState => MAX_MANIFEST,
            Self::SkillLink { .. } | Self::CodexSkillLink { .. } => 80,
            Self::McpConfig | Self::CodexMcpConfig | Self::AntigravityMcpConfig => 1024 * 1024,
            Self::Skill { components, .. }
            | Self::CodexSkill { components, .. }
            | Self::AntigravitySkill { components, .. }
                if components.last().is_some_and(|name| name != "SKILL.md") =>
            {
                1024 * 1024
            }
            _ => 256 * 1024,
        }
    }
}

fn portable(name: &str) -> bool {
    !name.is_empty()
        && name.is_ascii()
        && name.len() <= 255
        && name != "."
        && name != ".."
        && safe_fs::permitted_component(name)
        && !name.contains('~')
        && !name
            .chars()
            .any(|c| c.is_control() || "\\/<>\"|?*".contains(c))
}

/// Caller-owned bytes. Intentionally no Debug or serialization of content.
/// Both sides are zeroized on drop, because `mcpConfig` sides hold MCP secrets.
pub struct FileChange {
    pub target: TargetFile,
    pub expected: Option<Vec<u8>>,
    pub replacement: Option<Vec<u8>>,
}
impl Drop for FileChange {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.expected.zeroize();
        self.replacement.zeroize();
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransactionError {
    Invalid,
    Limit,
    Conflict,
    SkillLinkUnavailable,
    SkillLinkRecovery,
    Unavailable,
    RecoveryRequired,
    NoChanges,
    /// The backup key is missing or the OS keyring is locked or unavailable.
    Keyring,
}
impl std::fmt::Display for TransactionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Invalid => "The file transaction contains an invalid or unsafe target.",
            Self::Limit => "The file transaction exceeds its file or size limit.",
            Self::Conflict => "An agent file changed. Rebuild the plan before trying again.",
            Self::SkillLinkUnavailable => "Changes to existing skill links are temporarily unavailable. New skills use copies; existing links remain unchanged.",
            Self::SkillLinkRecovery => "This pending transaction contains a skill link change that cannot currently be recovered safely. Its files and backup remain in place.",
            Self::Unavailable => "The file transaction is unavailable. Check local permissions and free space.",
            Self::RecoveryRequired => "A pending file transaction needs recovery. Keep its local backup and resolve recovery before retrying.",
            Self::NoChanges => "The file transaction has no changes to apply.",
            Self::Keyring => "The OS keyring is locked or unavailable, or the backup key is missing. Unlock the keyring and try again.",
        })
    }
}
impl std::error::Error for TransactionError {}
fn unavailable(_: io::Error) -> TransactionError {
    TransactionError::Unavailable
}

pub struct TransactionRecord {
    pub id: String,
    pub files: usize,
}
pub enum Recovery {
    NothingPending,
    RolledBack(TransactionRecord),
    Completed(TransactionRecord),
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    target: TargetFile,
    before: Option<usize>,
    after: Option<usize>,
}
#[derive(Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum TransactionAgent {
    Codex,
    Antigravity,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    antigravity_skills: BTreeMap<String, (u64, u64)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    skill_root: Option<codex::SkillRootBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agent: Option<TransactionAgent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    identity: Option<(u64, u64)>,
    version: u8,
    id: String,
    entries: Vec<Entry>,
    /// Version 6: the registered project whose files the record changes (ADR 0027).
    /// Version 7 also admits `mcpConfig` (its project member).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project: Option<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    skill_root: Option<codex::SkillRootBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agent: Option<TransactionAgent>,
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project: Option<String>,
    /// File ID of the project folder at apply time; recovery requires the same folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    identity: Option<(u64, u64)>,
}

/// Existing trusted roots only. It is never constructed from frontend paths.
pub struct FileTransactions {
    seiri: Dir,
    claude: Dir,
    /// Absolute paths for the link API, which has no directory-handle variant.
    active: PathBuf,
    /// Absolute `skills` folder of the Claude root, for junction creation on Windows.
    claude_skills: PathBuf,
    /// The parent of the Claude root, which holds `.claude.json`.
    home: Option<Dir>,
    keys: Option<Arc<dyn Vault>>,
    /// Set for a project transaction; targets then resolve below the project folder.
    project: Option<ProjectScope>,
    codex: Option<codex::CodexScope>,
    antigravity: Option<antigravity::AntigravityScope>,
}
impl FileTransactions {
    pub fn open(seiri_root: &Path, claude_root: &Path) -> Result<Self, TransactionError> {
        let seiri = safe_fs::open_root(seiri_root).map_err(unavailable)?;
        let claude = safe_fs::open_root(claude_root).map_err(unavailable)?;
        // Link targets use one stable spelling, whatever form the caller passed.
        let active = stable_path(seiri_root)?.join("active");
        let claude_skills = stable_path(claude_root)?.join("skills");
        Ok(Self {
            seiri,
            claude,
            active,
            claude_skills,
            home: None,
            keys: None,
            project: None,
            codex: None,
            antigravity: None,
        })
    }

    /// Also admits `mcpConfig`, whose backup sides use the key from `keys`.
    pub fn open_with_keys(
        seiri_root: &Path,
        claude_root: &Path,
        keys: Arc<dyn Vault>,
    ) -> Result<Self, TransactionError> {
        let home = claude_root.parent().ok_or(TransactionError::Unavailable)?;
        Ok(Self {
            home: Some(safe_fs::open_root(home).map_err(unavailable)?),
            keys: Some(keys),
            ..Self::open(seiri_root, claude_root)?
        })
    }

    pub fn apply(&self, changes: Vec<FileChange>) -> Result<TransactionRecord, TransactionError> {
        self.apply_with(changes, |_| Ok(()))
    }

    fn apply_with(
        &self,
        changes: Vec<FileChange>,
        before_write: impl FnMut(usize) -> Result<(), TransactionError>,
    ) -> Result<TransactionRecord, TransactionError> {
        let _lock = self.lock()?;
        self.apply_locked(unique_id(), changes, false, before_write)
    }

    fn apply_locked(
        &self,
        id: String,
        changes: Vec<FileChange>,
        released: bool,
        mut before_write: impl FnMut(usize) -> Result<(), TransactionError>,
    ) -> Result<TransactionRecord, TransactionError> {
        if self.pending()?.is_some() {
            return Err(TransactionError::RecoveryRequired);
        }
        validate_changes(&changes)?;
        self.check_scope(&changes)?;
        guard_link_changes(&changes)?;
        if changes
            .iter()
            .all(|change| change.expected == change.replacement)
        {
            return Err(TransactionError::NoChanges);
        }
        let bindings = self.antigravity_skill_identities()?;
        if changes.iter().any(|change| matches!(&change.target, TargetFile::AntigravitySkill { name, .. } if !bindings.contains_key(name))) {
            return Err(TransactionError::Conflict);
        }
        self.check_antigravity_changes(&changes)?;
        for change in &changes {
            self.check(change, &change.expected)?;
        }
        if !valid_id(&id) {
            return Err(TransactionError::Invalid);
        }
        let backups = child(&self.seiri, "backups", true)?;
        // Exclusive record directory: no operation can overwrite a previous backup.
        backups.create_dir(&id).map_err(unavailable)?;
        let record = child(&backups, &id, false)?;
        record.create_dir("activation").map_err(unavailable)?;
        let record = child(&record, "activation", false)?;
        let before = child(&record, "before", true)?;
        let after = child(&record, "after", true)?;
        let key = changes
            .iter()
            .any(|change| change.target.encrypted())
            .then(|| self.backup_key(true))
            .transpose()?;
        let project = self.project.as_ref().map(|scope| scope.id.clone());
        let manifest = Manifest {
            antigravity_skills: self.antigravity_skill_identities()?,
            skill_root: self.skill_root_binding(),
            agent: self.agent(),
            identity: self
                .codex
                .as_ref()
                .map(|scope| scope.identity)
                .or_else(|| self.antigravity.as_ref().map(|scope| scope.identity)),
            version: if self.codex.is_some() {
                8
            } else if self.antigravity.is_some() {
                9
            } else {
                match (&project, key.is_some()) {
                    (None, _) => 5,
                    (Some(_), false) => 6,
                    (Some(_), true) => 7,
                }
            },
            project: project.clone(),
            id: id.clone(),
            entries: changes
                .iter()
                .map(|change| Entry {
                    target: change.target.clone(),
                    before: change.expected.as_ref().map(Vec::len),
                    after: change.replacement.as_ref().map(Vec::len),
                })
                .collect(),
        };
        let encoded = serde_json::to_vec(&manifest).map_err(|_| TransactionError::Invalid)?;
        if encoded.len() > MAX_MANIFEST {
            return Err(TransactionError::Limit);
        }
        for (index, change) in changes.iter().enumerate() {
            for (dir, side, bytes) in [
                (&before, true, &change.expected),
                (&after, false, &change.replacement),
            ] {
                if let Some(bytes) = bytes {
                    let stored = stored(key.as_deref(), &id, index, side, &change.target, bytes)?;
                    publish(dir, &format!("{index}.bin"), &stored)?;
                }
            }
        }
        publish(&record, "manifest.json", &encoded)?;
        if released {
            // Undo would restore MCP ownership that points to unreadable records.
            publish(&record, RELEASED, b"1")?;
        }
        let pointer = serde_json::to_vec(&Pending {
            skill_root: self.skill_root_binding(),
            agent: self.agent(),
            id: id.clone(),
            project,
            identity: self.scope_identity(),
        })
        .map_err(|_| TransactionError::Invalid)?;
        publish(&self.seiri, PENDING, &pointer).map_err(|_| TransactionError::RecoveryRequired)?;
        let result = (|| {
            // Recheck the entire plan after the durable backup and lock exist.
            for change in &changes {
                self.check(change, &change.expected)?;
            }
            for (index, change) in changes.iter().enumerate() {
                before_write(index)?;
                self.check(change, &change.expected)?;
                if change.expected != change.replacement {
                    self.write(
                        &change.target,
                        change.replacement.as_deref(),
                        &change.expected,
                    )?;
                }
            }
            Ok(())
        })();
        match result {
            Ok(()) => {
                // Once completion publication is attempted, recovery decides whether
                // the durable marker committed. Never roll back past this boundary.
                publish(&record, "completed", b"1")
                    .map_err(|_| TransactionError::RecoveryRequired)?;
                self.clear_pending()?;
                Ok(TransactionRecord {
                    id,
                    files: changes.len(),
                })
            }
            Err(error) => {
                self.rollback(&changes)
                    .map_err(|_| TransactionError::RecoveryRequired)?;
                publish(&record, "rolled-back", b"1")
                    .map_err(|_| TransactionError::RecoveryRequired)?;
                self.clear_pending()?;
                Err(error)
            }
        }
    }

    pub fn undo(&self, id: &str) -> Result<TransactionRecord, TransactionError> {
        let _lock = self.lock()?;
        if self.pending()?.is_some() {
            return Err(TransactionError::RecoveryRequired);
        }
        let (record, changes) = self.load(id)?;
        if !marker(&record, "completed")?
            || marker(&record, "rolled-back")?
            || marker(&record, RELEASED)?
        {
            return Err(TransactionError::Invalid);
        }
        let mut reversed = Vec::with_capacity(changes.len());
        for mut change in changes {
            let mut change = FileChange {
                target: change.target.clone(),
                expected: change.replacement.take(),
                replacement: change.expected.take(),
            };
            if self.is_global_claude_file(&change.target) {
                use zeroize::Zeroize;
                let mut live = Zeroizing::new(self.read(&change.target)?);
                if *live != change.expected && *live == change.replacement {
                    change.expected.zeroize();
                    change.expected = live.take();
                }
            }
            if change.target == TargetFile::McpConfig {
                self.merge_undo(&mut change)?;
            }
            reversed.push(change);
        }
        self.apply_locked(unique_id(), reversed, false, |_| Ok(()))
    }

    /// Explicit only. Nothing reads or changes agent files automatically on startup.
    pub fn recover(&self) -> Result<Recovery, TransactionError> {
        self.recover_with(false)
    }
    pub(crate) fn recover_legacy(&self) -> Result<Recovery, TransactionError> {
        self.recover_with_guard(false, true)
    }

    /// Recovery after a lost backup key: rolls back every plaintext target and
    /// leaves `~/.claude.json` as it is (ADR 0026). Never decrypts a side.
    pub(crate) fn recover_without_mcp(&self) -> Result<Recovery, TransactionError> {
        self.recover_with(true)
    }

    fn recover_with(&self, skip_mcp: bool) -> Result<Recovery, TransactionError> {
        self.recover_with_guard(skip_mcp, false)
    }
    fn recover_with_guard(
        &self,
        skip_mcp: bool,
        legacy: bool,
    ) -> Result<Recovery, TransactionError> {
        // Legacy lost-key routing has no authority to release a Codex or Antigravity record.
        if skip_mcp && (self.codex.is_some() || self.antigravity.is_some()) {
            return Err(TransactionError::Invalid);
        }
        let _lock = self.lock()?;
        if legacy {
            self.refuse_antigravity_state()?;
        }
        let Some(pending) = self.pending()? else {
            return Ok(Recovery::NothingPending);
        };
        if !self.matches_pending(&pending) {
            return Err(TransactionError::RecoveryRequired);
        }
        // Check every link before even cleaning transaction temporaries: a rollback
        // requiring a link mutation cannot be performed safely yet.
        let pending_archive = self
            .archive(&pending.id, false)
            .map_err(|_| TransactionError::RecoveryRequired)?;
        // Finalized global Claude recovery only removes the Seiri pending pointer;
        // it does not inspect or change agent links or temporary files.
        let already_completed = marker(&pending_archive.record, "completed")?;
        let already_rolled_back = marker(&pending_archive.record, "rolled-back")?;
        if already_completed && already_rolled_back {
            return Err(TransactionError::RecoveryRequired);
        }
        if self.codex.is_some()
            && !self.detached_codex()
            && already_completed
            && pending_archive
                .manifest
                .entries
                .iter()
                .any(|entry| is_skill_link(&entry.target))
        {
            let (_, changes) = self
                .load_with(&pending.id, skip_mcp)
                .map_err(|_| TransactionError::RecoveryRequired)?;
            self.check_scope(&changes)
                .map_err(|_| TransactionError::RecoveryRequired)?;
            self.ensure_codex_temporary_absent(&pending.id)
                .map_err(|_| TransactionError::RecoveryRequired)?;
            let result = TransactionRecord {
                id: pending.id,
                files: changes.len(),
            };
            self.clear_pending()?;
            return Ok(Recovery::Completed(result));
        }
        let finalized_global = self.codex.is_none()
            && self.antigravity.is_none()
            && self.project.is_none()
            && (already_completed || already_rolled_back);
        if !finalized_global
            && pending_archive
                .manifest
                .entries
                .iter()
                .any(|entry| is_skill_link(&entry.target))
        {
            let (_, pending_changes) = self
                .load_with(&pending.id, skip_mcp)
                .map_err(|_| TransactionError::RecoveryRequired)?;
            self.guard_link_rollback(&pending_changes)
                .map_err(link_recovery_error)?;
        }
        if self.codex.is_some() {
            let archive = self
                .archive(&pending.id, false)
                .map_err(|_| TransactionError::RecoveryRequired)?;
            let state_only = archive
                .manifest
                .entries
                .iter()
                .all(|entry| entry.target == TargetFile::CodexState);
            if marker(&archive.record, RELEASED)? && !self.detached_codex() && !state_only {
                self.clean_codex_temporary(&pending.id)?;
                self.clear_pending()?;
                return Ok(Recovery::Completed(TransactionRecord {
                    id: pending.id,
                    files: 1,
                }));
            }
            // A crash can leave the exclusive temporary name occupied.
            if !self.detached_codex() {
                self.clean_codex_temporary(&pending.id)?;
            }
        }
        if self.antigravity.is_some() {
            let state_only = pending_archive
                .manifest
                .entries
                .iter()
                .all(|entry| entry.target == TargetFile::AntigravityState);
            if !self.detached_antigravity() {
                // The exact reserved temporary is the only entry recovery may remove.
                self.clean_antigravity_temporary(&pending.id)?;
            }
            if marker(&pending_archive.record, RELEASED)?
                && !self.detached_antigravity()
                && !state_only
            {
                self.clear_pending()?;
                return Ok(Recovery::Completed(TransactionRecord {
                    id: pending.id,
                    files: 1,
                }));
            }
        }
        let (record, changes) = self
            .load_with(&pending.id, skip_mcp)
            .map_err(|_| TransactionError::RecoveryRequired)?;
        let result = TransactionRecord {
            id: pending.id,
            files: changes.len(),
        };
        self.check_scope(&changes)
            .map_err(|_| TransactionError::RecoveryRequired)?;
        let completed = marker(&record, "completed")?;
        let rolled_back = marker(&record, "rolled-back")?;
        if completed && rolled_back {
            return Err(TransactionError::RecoveryRequired);
        }
        if completed {
            self.clean_temporaries(&changes, &result.id)?;
            self.clear_pending()?;
            return Ok(Recovery::Completed(result));
        }
        if rolled_back && finalized_global {
            self.clear_pending()?;
            return Ok(Recovery::RolledBack(result));
        }
        self.rollback(&changes)
            .map_err(|_| TransactionError::RecoveryRequired)?;
        if !marker(&record, "rolled-back")? {
            publish(&record, "rolled-back", b"1")
                .map_err(|_| TransactionError::RecoveryRequired)?;
        }
        self.clean_temporaries(&changes, &result.id)?;
        self.clear_pending()?;
        Ok(Recovery::RolledBack(result))
    }

    fn pending(&self) -> Result<Option<Pending>, TransactionError> {
        match safe_fs::read(&self.seiri, Path::new(PENDING), 512) {
            Ok(bytes) => {
                let pointer: Pending = serde_json::from_slice(&bytes)
                    .map_err(|_| TransactionError::RecoveryRequired)?;
                if !valid_id(&pointer.id)
                    || (pointer.agent.is_none() && pointer.skill_root.is_some())
                    || pointer
                        .project
                        .as_deref()
                        .is_some_and(|id| !project::valid_project_id(id))
                    || match pointer.agent {
                        None => pointer.project.is_some() != pointer.identity.is_some(),
                        Some(TransactionAgent::Codex) => {
                            pointer.project.is_some() || pointer.identity.is_none()
                        }
                        Some(TransactionAgent::Antigravity) => {
                            pointer.project.is_some()
                                || pointer.skill_root.is_some()
                                || pointer.identity.is_none()
                        }
                    }
                {
                    return Err(TransactionError::RecoveryRequired);
                }
                Ok(Some(pointer))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(TransactionError::RecoveryRequired),
        }
    }

    pub(crate) fn has_pending(&self) -> Result<bool, TransactionError> {
        self.pending().map(|pending| pending.is_some())
    }

    /// Link changes are allowed on every platform (ADR 0024), so a pending link
    /// rollback is never blocked. Kept as one hook for the activation callers.
    pub(crate) fn pending_link_recovery_blocked(&self) -> Result<bool, TransactionError> {
        Ok(false)
    }

    /// True when the pending record has an encrypted `mcpConfig` side and the
    /// backup key cannot be read. The preview then offers the MCP release.
    pub(crate) fn pending_key_missing(&self) -> Result<bool, TransactionError> {
        let Some(pending) = self.pending()? else {
            return Ok(false);
        };
        let archive = self.archive(&pending.id, false)?;
        if !archive
            .manifest
            .entries
            .iter()
            .any(|entry| entry.target.encrypted())
        {
            return Ok(false);
        }
        Ok(matches!(
            self.backup_key(false),
            Err(TransactionError::Keyring)
        ))
    }

    pub(crate) fn apply_named(
        &self,
        id: String,
        changes: Vec<FileChange>,
    ) -> Result<TransactionRecord, TransactionError> {
        let _lock = self.lock()?;
        self.apply_locked(id, changes, false, |_| Ok(()))
    }

    fn lock(&self) -> Result<std::fs::File, TransactionError> {
        lock_seiri(&self.seiri)
    }
    fn clear_pending(&self) -> Result<(), TransactionError> {
        self.seiri
            .remove_file(PENDING)
            .map_err(|_| TransactionError::RecoveryRequired)
    }
    fn check(
        &self,
        change: &FileChange,
        expected: &Option<Vec<u8>>,
    ) -> Result<(), TransactionError> {
        self.check_target(&change.target, expected)
    }
    fn check_target(
        &self,
        target: &TargetFile,
        expected: &Option<Vec<u8>>,
    ) -> Result<(), TransactionError> {
        if *Zeroizing::new(self.read(target)?) != *expected {
            return Err(TransactionError::Conflict);
        }
        Ok(())
    }
    pub(crate) fn is_global_claude_file(&self, target: &TargetFile) -> bool {
        self.project.is_none() && target.is_claude_file()
    }

    pub(crate) fn read(&self, target: &TargetFile) -> Result<Option<Vec<u8>>, TransactionError> {
        self.admit_target(target)?;
        if *target == TargetFile::AntigravityMcpConfig {
            return self.read_antigravity();
        }
        if *target == TargetFile::CodexMcpConfig {
            return self.read_codex();
        }
        if let TargetFile::CodexSkillLink { name } = target {
            return self.read_codex_link(name);
        }
        if let TargetFile::SkillLink { name } = target {
            if self.project.is_some() {
                return Err(TransactionError::Invalid);
            }
            return self.read_link(name);
        }
        if *target == TargetFile::McpConfig {
            return self.read_mcp();
        }
        let Some((root, path)) = self.location(target, false)? else {
            return Ok(None);
        };
        match safe_fs::read(&root, &path, target.limit()) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(TransactionError::Invalid),
        }
    }
    /// Writes `bytes` only while the target still holds `expected`. Files are rechecked
    /// after the temporary file is flushed, right before the rename or removal.
    fn write(
        &self,
        target: &TargetFile,
        bytes: Option<&[u8]>,
        expected: &Option<Vec<u8>>,
    ) -> Result<(), TransactionError> {
        self.admit_target(target)?;
        if *target == TargetFile::AntigravityMcpConfig {
            return self.write_antigravity_with(bytes, expected, || {});
        }
        if let TargetFile::CodexSkillLink { name } = target {
            return self.write_codex_link(name, bytes, expected);
        }
        if let TargetFile::SkillLink { name } = target {
            if self.project.is_some() {
                return Err(TransactionError::Invalid);
            }
            return self.write_link(name, bytes, expected);
        }
        if *target == TargetFile::CodexMcpConfig {
            return self.write_codex_with(bytes, expected, || {});
        }
        let guard = || self.check_target(target, expected);
        if *target == TargetFile::McpConfig {
            return self.write_mcp(bytes, guard);
        }
        let Some((mut parent, path)) = self.location(target, bytes.is_some())? else {
            // A missing folder holds no file to remove.
            if bytes.is_some() {
                return Err(TransactionError::Invalid);
            }
            return guard();
        };
        for part in path.parent().ok_or(TransactionError::Invalid)?.components() {
            parent = child(
                &parent,
                part.as_os_str().to_str().ok_or(TransactionError::Invalid)?,
                bytes.is_some(),
            )?;
        }
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(TransactionError::Invalid)?;
        replace_file(&parent, name, bytes, guard)
    }
    fn rollback(&self, changes: &[FileChange]) -> Result<(), TransactionError> {
        self.guard_link_rollback(changes)?;
        // Check all targets before any restoration; unknown edits must not be overwritten.
        for change in changes {
            if !known(change, &Zeroizing::new(self.read(&change.target)?)) {
                return Err(TransactionError::Conflict);
            }
        }
        for change in changes.iter().rev() {
            let current = Zeroizing::new(self.read(&change.target)?);
            if *current == change.expected {
                continue;
            }
            if !known(change, &current) {
                return Err(TransactionError::Conflict);
            }
            self.write(&change.target, change.expected.as_deref(), &current)?;
        }
        Ok(())
    }
    fn guard_link_rollback(&self, changes: &[FileChange]) -> Result<(), TransactionError> {
        // `rollback` checks every live link against the journal before it restores one.
        guard_link_changes(changes)
    }
    fn load(&self, id: &str) -> Result<(Dir, Vec<FileChange>), TransactionError> {
        self.load_with(id, false)
    }
    fn load_with(
        &self,
        id: &str,
        skip_mcp: bool,
    ) -> Result<(Dir, Vec<FileChange>), TransactionError> {
        let archive = self.archive(id, false)?;
        let mut changes = Vec::new();
        for (index, entry) in archive.manifest.entries.iter().enumerate() {
            if skip_mcp && entry.target.encrypted() {
                continue;
            }
            let mut change = FileChange {
                target: entry.target.clone(),
                expected: archive.side(index, true, &entry.target)?,
                replacement: None,
            };
            // FileChange zeroizes the first side if reading the second side fails.
            change.replacement = archive.side(index, false, &entry.target)?;
            changes.push(change);
        }
        Ok((archive.record, changes))
    }

    pub(crate) fn committed_archive(
        &self,
        id: &str,
    ) -> Result<TransactionArchive, TransactionError> {
        let archive = self.archive(id, true)?;
        if !marker(&archive.record, "completed")? || marker(&archive.record, "rolled-back")? {
            return Err(TransactionError::Invalid);
        }
        Ok(archive)
    }

    /// Read a completed Codex record as input to a newly scoped transaction.
    pub(crate) fn codex_undo_source(
        &self,
        id: &str,
        skip_mcp: bool,
    ) -> Result<Vec<FileChange>, TransactionError> {
        if self.codex.is_none() || self.detached_codex() {
            return Err(TransactionError::Invalid);
        }
        let archive = self.committed_archive(id)?;
        if marker(&archive.record, RELEASED)? {
            return Err(TransactionError::Invalid);
        }
        let mut changes = Vec::with_capacity(archive.manifest.entries.len());
        for (index, entry) in archive.manifest.entries.iter().enumerate() {
            if skip_mcp && entry.target == TargetFile::CodexMcpConfig {
                continue;
            }
            let mut change = FileChange {
                target: entry.target.clone(),
                expected: archive.side(index, true, &entry.target)?,
                replacement: None,
            };
            change.replacement = archive.side(index, false, &entry.target)?;
            changes.push(change);
        }
        Ok(changes)
    }

    /// Read a completed Antigravity record as input to a newly scoped transaction.
    pub(crate) fn antigravity_undo_source(
        &self,
        id: &str,
        skip_mcp: bool,
    ) -> Result<Vec<FileChange>, TransactionError> {
        if self.antigravity.is_none() || self.detached_antigravity() {
            return Err(TransactionError::Invalid);
        }
        let archive = self.committed_archive(id)?;
        if marker(&archive.record, RELEASED)? {
            return Err(TransactionError::Invalid);
        }
        let mut changes = Vec::with_capacity(archive.manifest.entries.len());
        for (index, entry) in archive.manifest.entries.iter().enumerate() {
            if skip_mcp && entry.target == TargetFile::AntigravityMcpConfig {
                continue;
            }
            let mut change = FileChange {
                target: entry.target.clone(),
                expected: archive.side(index, true, &entry.target)?,
                replacement: None,
            };
            change.replacement = archive.side(index, false, &entry.target)?;
            changes.push(change);
        }
        Ok(changes)
    }

    fn archive(&self, id: &str, historical: bool) -> Result<TransactionArchive, TransactionError> {
        if !valid_id(id) {
            return Err(TransactionError::Invalid);
        }
        let record = safe_fs::open_dir(
            &self.seiri,
            &Path::new("backups").join(id).join("activation"),
        )
        .map_err(unavailable)?;
        let bytes = safe_fs::read(&record, Path::new("manifest.json"), MAX_MANIFEST)
            .map_err(unavailable)?;
        let manifest: Manifest =
            serde_json::from_slice(&bytes).map_err(|_| TransactionError::Invalid)?;
        self.validate_manifest_scope(&manifest, historical)?;
        if manifest.id != id || manifest.entries.is_empty() || manifest.entries.len() > MAX_FILES {
            return Err(TransactionError::Invalid);
        }
        let mut total = 0usize;
        let mut targets = Vec::new();
        for entry in &manifest.entries {
            self.admit_archive_target(&entry.target)?;
            if (manifest.version == 1 && entry.target == TargetFile::ActivationState)
                || (manifest.version < 3 && matches!(entry.target, TargetFile::SkillLink { .. }))
                || (manifest.version < 4 && entry.target == TargetFile::Settings)
                || (manifest.version < 5 && entry.target == TargetFile::McpConfig)
                || (manifest.version >= 6 && matches!(entry.target, TargetFile::SkillLink { .. }))
                || (manifest.version == 6 && entry.target == TargetFile::McpConfig)
            {
                return Err(TransactionError::Invalid);
            }
            targets.push(entry.target.path()?);
            for len in [entry.before, entry.after].into_iter().flatten() {
                if len > entry.target.limit() {
                    return Err(TransactionError::Limit);
                }
                total = total.checked_add(len).ok_or(TransactionError::Limit)?;
                if total > MAX_BYTES {
                    return Err(TransactionError::Limit);
                }
            }
        }
        validate_paths(&targets)?;
        Ok(TransactionArchive {
            id: id.to_owned(),
            record,
            manifest,
            manifest_bytes: bytes.len(),
            keys: self.keys.clone(),
            state_only: self.detached_codex() || self.detached_antigravity(),
            key: std::cell::OnceCell::new(),
        })
    }
}

/// A rollback may restore the recorded before or after value. A link swap removes the
/// old link before it creates the new one, so an absent link is also a Seiri state.
fn known(change: &FileChange, current: &Option<Vec<u8>>) -> bool {
    *current == change.expected
        || *current == change.replacement
        // A crash between the removal of the old link and the creation of the new one.
        || (current.is_none()
            && is_skill_link(&change.target)
            && change.expected.is_some()
            && change.replacement.is_some()
            && change.expected != change.replacement)
}
fn snapshot_id(bytes: &[u8]) -> Option<&str> {
    std::str::from_utf8(bytes).ok().filter(|id| valid_id(id))
}
/// Canonical form of an existing root, without the Windows verbatim prefix.
/// Fails closed: a root that cannot be canonicalized never gets a fallback spelling.
fn stable_path(root: &Path) -> Result<PathBuf, TransactionError> {
    std::fs::canonicalize(root)
        .map(|path| plain(&path))
        .map_err(unavailable)
}
/// Strips the Windows verbatim prefix, which junction targets never carry.
fn plain(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let mut parts = path.components();
        if let Some(Component::Prefix(prefix)) = parts.next() {
            if let Prefix::VerbatimDisk(disk) = prefix.kind() {
                let mut plain = PathBuf::from(format!("{}:\\", char::from(disk)));
                plain.extend(parts.filter(|part| !matches!(part, Component::RootDir)));
                return plain;
            }
        }
    }
    path.to_owned()
}
pub(crate) fn valid_id(id: &str) -> bool {
    id.len() <= 80
        && id.split('-').count() == 3
        && id
            .split('-')
            .all(|part| !part.is_empty() && part.bytes().all(|c| c.is_ascii_digit()))
}
fn marker(dir: &Dir, name: &str) -> Result<bool, TransactionError> {
    match safe_fs::read(dir, Path::new(name), 1) {
        Ok(bytes) if bytes == b"1" => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        _ => Err(TransactionError::RecoveryRequired),
    }
}
fn is_skill_link(target: &TargetFile) -> bool {
    matches!(
        target,
        TargetFile::SkillLink { .. } | TargetFile::CodexSkillLink { .. }
    )
}

/// Link changes are allowed on every platform (ADR 0024). Kept as one hook so the
/// callers need no platform checks.
pub(crate) fn guard_link_changes(_changes: &[FileChange]) -> Result<(), TransactionError> {
    Ok(())
}

fn link_recovery_error(error: TransactionError) -> TransactionError {
    if error == TransactionError::SkillLinkUnavailable {
        TransactionError::SkillLinkRecovery
    } else {
        TransactionError::RecoveryRequired
    }
}

pub(crate) fn validate_changes(changes: &[FileChange]) -> Result<(), TransactionError> {
    if changes.len() > MAX_FILES {
        return Err(TransactionError::Limit);
    }
    let mut total = 0usize;
    let mut paths = Vec::new();
    for change in changes {
        paths.push(change.target.path()?);
        for bytes in [&change.expected, &change.replacement]
            .into_iter()
            .flatten()
        {
            if matches!(
                change.target,
                TargetFile::SkillLink { .. } | TargetFile::CodexSkillLink { .. }
            ) && snapshot_id(bytes).is_none()
            {
                return Err(TransactionError::Invalid);
            }
            if bytes.len() > change.target.limit() {
                return Err(TransactionError::Limit);
            }
            total = total
                .checked_add(bytes.len())
                .ok_or(TransactionError::Limit)?;
            if total > MAX_BYTES {
                return Err(TransactionError::Limit);
            }
        }
    }
    validate_paths(&paths)
}
fn validate_paths(paths: &[PathBuf]) -> Result<(), TransactionError> {
    let mut seen = BTreeSet::new();
    for path in paths {
        let normalized = path
            .iter()
            .map(|part| part.to_string_lossy().to_lowercase())
            .collect::<Vec<_>>()
            .join("/");
        if !seen.insert(normalized) {
            return Err(TransactionError::Invalid);
        }
    }
    if seen.iter().any(|path| {
        path.rmatch_indices('/')
            .any(|(index, _)| seen.contains(&path[..index]))
    }) {
        return Err(TransactionError::Invalid);
    }
    Ok(())
}

mod archive;
mod codex;
pub use codex::CodexProfileRoots;
mod antigravity;
pub use antigravity::AntigravityRoots;
pub(crate) use codex::SkillRootBinding;
mod fs_ops;
mod group;
use group::Capture;
pub use group::{apply_group, recover_group, GroupMember, SkillFinalize};
pub(crate) use group::{release_group_pending, undo_group, UndoSource};
mod links;
mod mcp_config;
mod project;
use crate::backup_crypto::OVERHEAD;
pub(crate) use archive::TransactionArchive;
#[cfg(test)]
use fs_ops::atomic_file_with;
pub(crate) use fs_ops::lock_seiri;
use fs_ops::{child, publish, replace_file};
use mcp_config::stored;
pub(crate) use project::{folder_identity, ProjectScope, PROJECT_FOLDERS};
#[cfg(test)]
mod tests;
