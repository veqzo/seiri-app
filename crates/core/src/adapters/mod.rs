//! Read-only discovery is separate from future content import and activation.

pub mod claude_code;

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
