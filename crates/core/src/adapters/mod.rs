//! Adapter contract (meta repo: AGENT_ADAPTERS.md, "Adapter contract").
//!
//! Native callers choose every root. IPC must never supply a path.

pub mod antigravity;
pub mod claude_code;
mod claude_code_adapter;

pub use claude_code_adapter::ClaudeCodeAdapter;

use crate::activation::{self, PreviewError};
use crate::activation_apply::{ActivationError, Draft, PreparedActivation};
use crate::doctor;
use crate::file_transactions::TransactionRecord;
use crate::profile_store::ProfileStore;
use crate::profiles::AgentId;
use std::ffi::OsStr;
use std::io;
use std::path::PathBuf;

/// Neutral kinds supported by the initial agent inventory.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ItemKind {
    Instructions,
    Skill,
    Agent,
    Command,
}

/// A candidate file, not a parsed or imported library item.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InventoryItem {
    pub kind: ItemKind,
    /// Relative to the explicitly supplied agent configuration root.
    pub relative_path: PathBuf,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RootStatus {
    Missing,
    Present,
    Rejected,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum IssueKind {
    LinkOrReparsePoint,
    UnexpectedFileType,
    /// A regular file directly in `skills/`. Skills are folders, so Seiri ignores it.
    LooseSkillFile,
    MissingSkillManifest,
    CollectionLimitExceeded,
    Io(io::ErrorKind),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InventoryIssue {
    pub relative_path: PathBuf,
    pub kind: IssueKind,
}

/// Candidates and diagnostics must be consumed together; rejected or unreadable
/// paths do not mean that the corresponding configuration is empty.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Inventory {
    pub root_status: RootStatus,
    pub items: Vec<InventoryItem>,
    pub issues: Vec<InventoryIssue>,
}

/// Result of `detect()`. The binary is located, never executed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Detection {
    pub agent: AgentId,
    /// First match of the CLI name in the supplied search path.
    pub binary: Option<PathBuf>,
    pub config_root: RootStatus,
}

/// Result of `plan()`: the read-only comparison and the prepared activation.
pub struct Plan {
    pub comparison: activation::Preview,
    pub draft: Draft,
}

/// One agent behind the neutral profile model. `backup(plan)` is part of
/// `apply`: the file transaction backs up every target before it writes.
pub trait Adapter {
    fn agent(&self) -> AgentId;

    /// `search_path` has the format of `PATH`; the caller reads the variable.
    fn detect(&self, search_path: Option<&OsStr>) -> Detection;

    fn read(&self) -> Inventory;

    /// No writes. A blocked comparison removes the prepared plan.
    fn plan(&self, store: &ProfileStore, profile: &str) -> Result<Plan, PreviewError>;

    fn apply(
        &self,
        store: &ProfileStore,
        plan: PreparedActivation,
        acknowledged: bool,
    ) -> Result<TransactionRecord, ActivationError>;

    /// Undo the active transaction byte-identical.
    fn revert(
        &self,
        transaction: &str,
        acknowledged: bool,
    ) -> Result<TransactionRecord, ActivationError>;

    /// Finish an interrupted transaction from its journal.
    fn recover(&self, acknowledged: bool) -> Result<(), ActivationError>;

    /// Drop MCP ownership after a lost backup key; `~/.claude.json` stays unchanged.
    fn release_mcp(&self, acknowledged: bool) -> Result<(), ActivationError>;

    /// Read-only checks of the agent folder and the saved profiles.
    fn doctor(&self, store: &ProfileStore, search_path: Option<&OsStr>) -> doctor::Report;
}
