use super::TransactionError;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ActivationError {
    Expired,
    Unsupported,
    InstructionSections,
    SettingsKey,
    SettingsFile,
    Unavailable,
    Conflict,
    ManagedFileChanged,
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
            Self::ManagedFileChanged => "A file that Seiri manages was changed or removed outside Seiri, and Seiri does not overwrite it. Restore the file, or choose a profile without it, then refresh the preview.",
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
