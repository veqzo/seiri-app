const labels: Record<string, string> = { claude: "Claude Code", codex: "Codex", antigravity: "Antigravity" };

export function agentLabel(agent: string) {
  return labels[agent] ?? agent;
}

/** The distinct, known agents of a profile, in a stable order. */
export function groupAgents(targets: string[]) {
  return Object.keys(labels).filter((agent) => targets.includes(agent));
}

/** A profile with two or three distinct agents activates through the group commands. */
export function isGroupProfile(targets: string[]) {
  return groupAgents(targets).length >= 2;
}

export const groupMessages = {
  scope: "All selected agents change together under one backup. The Claude Code, Codex, shared agent and Antigravity folders must all exist, even when the profile targets only some of them.",
  pending: "A mixed-target activation is pending and needs recovery. Recover the whole group before any other change. Files and the group backup stay as they are until then.",
  released: "This group was released after a lost backup key. It cannot be undone. Activate the profile again to continue.",
  confirm(action: "apply" | "undo" | "recover" | "release", name: string) {
    switch (action) {
      case "apply": return `Apply the reviewed file changes for “${name}” to every selected agent? A backup will preserve the current files and active profiles.`;
      case "undo": return "Undo the last mixed-target activation for all agents together? This restores the files and active profiles from before that activation. Undo creates its own backup.";
      case "recover": return "Resolve the pending group from its local backup? Incomplete writes are rolled back in every agent; completed groups are retained.";
      case "release": return "Use this only when the MCP backup key is lost. The MCP configs stay as they are, and the servers that Seiri wrote stay as your own entries. Pending file changes of the group may be rolled back. Old MCP backups stay unreadable.";
    }
  },
  failed: {
    undo: "Undo stops before any change when a live file differs from what the activation wrote. This includes MCP configs such as ~/.claude.json, which an agent may edit on its own. Restore or move the changed file back, or activate the profile again, then refresh.",
    release: "The release was blocked. Check that all Claude Code, Codex and Antigravity sessions are closed, that no agent file changed since the activation, and that the Seiri backup key is really missing from the OS keyring. Then run the release again; repeating it is safe.",
    recover: "Recovery was blocked. A file changed after the activation, so Seiri keeps the group backup and overwrites nothing. Check the changed files, then try again.",
  } as Partial<Record<"apply" | "undo" | "recover" | "release", string>>,
};
