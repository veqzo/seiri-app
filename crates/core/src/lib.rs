//! Domain core for Seiri. No model calls or automatic access to agent homes.

pub mod activation;
pub mod activation_apply;
pub mod adapters;
pub mod backup_crypto;
pub mod codex_toml;
pub mod doctor;
pub mod file_transactions;
pub mod first_run;
pub mod instruction_sections;
pub mod library;
pub mod mcp;
mod mcp_overlay;
pub mod profile_store;
pub mod profiles;
mod project_shadowing;
pub mod project_store;
mod safe_fs;
mod secret_scan;
pub mod session_detect;
pub mod settings_overlay;
mod skill_link;
pub mod token_estimate;
