//! Claude Code behind the adapter contract. It composes the inventory, the
//! activation preview and the file activation; it adds no write path.

use super::claude_code::{ClaudeCodeInventory, InvalidRoot};
use super::{Adapter, Detection, Inventory, Plan};
use crate::activation::{self, PreviewError, Status};
use crate::activation_apply::{self, ActivationError, PreparedActivation};
use crate::doctor;
use crate::file_transactions::TransactionRecord;
use crate::first_run;
use crate::profile_store::ProfileStore;
use crate::profiles::AgentId;
use std::env;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

#[cfg(windows)]
const BINARY_NAMES: &[&str] = &["claude.exe", "claude.cmd"];
#[cfg(not(windows))]
const BINARY_NAMES: &[&str] = &["claude"];

const BLOCKED: &str = "Resolve blocked library or target comparisons before activation.";

pub struct ClaudeCodeAdapter {
    seiri: PathBuf,
    claude: PathBuf,
    inventory: ClaudeCodeInventory,
}

impl ClaudeCodeAdapter {
    /// Both roots are trusted absolute paths from a native caller.
    pub fn new(seiri: impl Into<PathBuf>, claude: impl Into<PathBuf>) -> Result<Self, InvalidRoot> {
        let seiri = seiri.into();
        if !seiri.is_absolute() {
            return Err(InvalidRoot);
        }
        let claude = claude.into();
        let inventory = ClaudeCodeInventory::new(claude.clone())?;
        Ok(Self {
            seiri,
            claude,
            inventory,
        })
    }

    /// Counts for the first-run screen; metadata only, no path in the result.
    pub fn setup(&self, search_path: Option<&OsStr>) -> first_run::Setup {
        first_run::summarize(&self.detect(search_path), &self.inventory.scan())
    }
}

impl Adapter for ClaudeCodeAdapter {
    fn agent(&self) -> AgentId {
        AgentId::Claude
    }

    fn detect(&self, search_path: Option<&OsStr>) -> Detection {
        Detection {
            agent: AgentId::Claude,
            binary: search_path.and_then(find_binary),
            config_root: self.inventory.root_status(),
        }
    }

    fn read(&self) -> Inventory {
        self.inventory.scan()
    }

    fn plan(&self, store: &ProfileStore, profile: &str) -> Result<Plan, PreviewError> {
        let comparison = activation::preview(store, &self.seiri, &self.claude, profile)?;
        let mut draft = activation_apply::prepare(store, &self.seiri, &self.claude, profile);
        if comparison
            .rows
            .iter()
            .any(|row| row.status == Status::Blocked)
        {
            draft.plan = None;
            draft.view.blockers.push(BLOCKED.into());
        }
        Ok(Plan { comparison, draft })
    }

    fn apply(
        &self,
        store: &ProfileStore,
        plan: PreparedActivation,
        acknowledged: bool,
    ) -> Result<TransactionRecord, ActivationError> {
        plan.apply(store, &self.seiri, &self.claude, acknowledged)
    }

    fn revert(
        &self,
        transaction: &str,
        acknowledged: bool,
    ) -> Result<TransactionRecord, ActivationError> {
        activation_apply::undo(&self.seiri, &self.claude, transaction, acknowledged)
    }

    fn recover(&self, acknowledged: bool) -> Result<(), ActivationError> {
        activation_apply::recover(&self.seiri, &self.claude, acknowledged)
    }

    fn release_mcp(&self, acknowledged: bool) -> Result<(), ActivationError> {
        activation_apply::release_mcp(&self.seiri, &self.claude, acknowledged)
    }

    fn doctor(&self, store: &ProfileStore, search_path: Option<&OsStr>) -> doctor::Report {
        let inventory = self.inventory.scan();
        doctor::claude(&self.claude, store, &self.detect(search_path), &inventory)
    }
}

/// Metadata only: relative entries are skipped so the working folder never
/// counts as a search location.
fn find_binary(search_path: &OsStr) -> Option<PathBuf> {
    env::split_paths(search_path)
        .filter(|folder| folder.is_absolute())
        .find_map(|folder| {
            BINARY_NAMES
                .iter()
                .map(|name| folder.join(name))
                .find(|candidate| is_file(candidate))
        })
}

fn is_file(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
}
