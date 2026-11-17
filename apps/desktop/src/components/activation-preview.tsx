import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";
import { RefreshCw, TriangleAlert } from "lucide-react";
import { Button } from "@/components/ui/button";
import { storageError } from "@/lib/profiles";
import type { ProjectScope } from "@/components/profiles";
import { ReleaseDialog } from "@/components/release-dialog";

interface Preview {
  profile: string;
  rows: {
    kind: string;
    name: string;
    target: string;
    status: "create" | "unchanged" | "replace" | "blocked" | "deferred";
    reason: "sourceUnavailable" | "targetUnavailable" | "instructionSections" | "mcpInPlan" | null;
  }[];
  toolRulesDeferred: boolean;
  codexHome?: string;
  codexHomeSource?: string;
  activation?: {
    token: string | null;
    activeProfile: string | null;
    undoTransaction: string | null;
    recoveryRequired: boolean;
    mcpRelease: boolean;
    mcpDriftRelease?: boolean;
    blockers: string[];
    changes: { target: string; action: "create" | "replace" | "restore" | "remove" }[];
    settings: SettingRow[];
    mcp: McpRow[];
    shadowing?: string[];
    managedFiles: number;
    runningSessions: number;
    sessionsUnverified: boolean;
  };
}
interface SettingRow {
  key: string;
  current: string | null;
  next: string | null;
  action: "set" | "unchanged" | "restore" | "remove" | "released";
  changedOutside: boolean;
}
interface McpRow {
  name: string;
  action: "add" | "replace" | "unchanged" | "restore" | "remove" | "released";
  changedOutside: boolean;
}
const mcpActions = {
  add: "Add",
  replace: "Replace current entry",
  unchanged: "Unchanged",
  restore: "Restore original entry",
  remove: "Remove (not set before)",
  released: "Keep current entry",
};
function settingChange(row: SettingRow) {
  switch (row.action) {
    case "set": return `${row.current ?? "Not set"} → ${row.next}`;
    case "unchanged": return `Unchanged: ${row.next}`;
    case "restore": return `Restore original: ${row.next}`;
    case "remove": return "Remove (not set before)";
    case "released": return `Keep current value: ${row.current ?? "Not set"}`;
  }
}
type Operation = "apply" | "undo" | "recover" | "release" | "releaseDrift";
interface AntigravityStatus { undoTransaction: string | null; recoveryRequired: boolean; otherRecoveryRequired: boolean; mcpRelease: boolean }
const operationLabels = { apply: "Activate file profile", undo: "Undo activation", recover: "Recover activation", release: "Release MCP ownership", releaseDrift: "Release changed Codex MCP ownership" };
const commands = { apply: "apply_profile_activation", undo: "undo_profile_activation", recover: "recover_profile_activation", release: "release_mcp_ownership", releaseDrift: "release_codex_mcp_ownership" } satisfies Record<Operation, string>;
const codexCommands = { apply: "apply_codex_activation", undo: "undo_codex_activation", recover: "recover_codex_activation", release: "release_mcp_ownership", releaseDrift: "release_codex_mcp_ownership" } satisfies Record<Operation, string>;
const antigravityCommands = { apply: "apply_antigravity_activation", undo: "undo_antigravity_activation", recover: "recover_antigravity_activation", release: "release_mcp_ownership", releaseDrift: "release_codex_mcp_ownership" } satisfies Record<Operation, string>;
// Recovery and MCP release use the global commands: the core routes recovery to the pending scope.
const projectCommands = { ...commands, apply: "apply_project_activation", undo: "undo_project_activation" } satisfies Record<Operation, string>;
const successMessages = {
  apply: "File profile activated. A local backup was saved.",
  undo: "Activation undone. Previous files and active profile restored.",
  recover: "Activation recovery completed. Review the refreshed state.",
  release: "MCP ownership released. ~/.claude.json was not changed.",
  releaseDrift: "Changed Codex MCP ownership released. Codex configuration was not changed.",
} satisfies Record<Operation, string>;
const labels = {
  create: "Would create",
  unchanged: "Unchanged",
  replace: "Would replace",
  blocked: "Blocked",
  deferred: "Compared below",
};
const reasons = {
  sourceUnavailable: "Library item is missing, unreadable or unsafe. Check the item and refresh.",
  targetUnavailable: "Target is unreadable or unsafe. Check the target and refresh.",
  instructionSections:
    "Instruction section markers are invalid, or the existing instruction file contains markers.",
  mcpInPlan: "Values stay in the OS keyring. The activation plan compares this server.",
};
function comparisonKey(preview: Preview) {
  return JSON.stringify({ ...preview, activation: preview.activation ? { ...preview.activation, token: null } : undefined });
}

export function ActivationPreview({ name, project, agent, onClose }: { name: string; project?: ProjectScope; agent: "claude" | "codex" | "antigravity"; onClose: () => void }) {
  const codex = agent === "codex";
  const antigravity = agent === "antigravity";
  const agentName = codex ? "Codex" : antigravity ? "Antigravity" : "Claude Code";
  const [request, setRequest] = useState(0);
  const [result, setResult] = useState<Preview | null>(null);
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(true);
  const [feedback, setFeedback] = useState("");
  const [confirmation, setConfirmation] = useState<Operation | null>(null);
  const [operation, setOperation] = useState<Operation | null>(null);
  const [acknowledged, setAcknowledged] = useState(false);
  const [actionFeedback, setActionFeedback] = useState("");
  const [actionError, setActionError] = useState("");
  const [releasing, setReleasing] = useState(false);
  const [recoveryStatus, setRecoveryStatus] = useState<AntigravityStatus | null>(null);
  const [checkingRecovery, setCheckingRecovery] = useState(false);
  const actionButton = useRef<HTMLButtonElement | null>(null);
  const dialog = useRef<HTMLDialogElement>(null);
  const previous = useRef<Preview | null>(null);
  const closeButton = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    closeButton.current?.focus();
  }, []);

  useEffect(() => {
    if (confirmation && !dialog.current?.open) dialog.current?.showModal();
    if (!confirmation && dialog.current?.open) {
      dialog.current.close();
      (actionButton.current?.isConnected ? actionButton.current : closeButton.current)?.focus();
    }
  }, [confirmation]);

  useEffect(() => {
    let cancelled = false;
    Promise.all([
      project
        ? invoke<Preview>("preview_project_activation", { project: project.id, name })
        : invoke<Preview>(codex ? "preview_codex_activation" : antigravity ? "preview_antigravity_activation" : "preview_profile_activation", { name }),
      new Promise<void>((resolve) => setTimeout(resolve, request > 0 ? 350 : 0)),
    ])
      .then(([result]) => {
        if (cancelled) return;
        if (request > 0) {
          setFeedback(previous.current && comparisonKey(previous.current) === comparisonKey(result)
            ? "Preview refreshed. Result unchanged."
            : "Preview refreshed. Result updated.");
        }
        previous.current = result;
        setResult(result);
        setLoading(false);
      })
      .catch((error: unknown) => {
        if (!cancelled) {
          setError(storageError(error));
          setLoading(false);
        }
      });
    return () => { cancelled = true; };
  }, [name, project, request, codex, antigravity]);

  function refresh() {
    setLoading(true);
    setFeedback("");
    setError("");
    setActionError("");
    setRecoveryStatus(null);
    setRequest((value) => value + 1);
  }

  async function checkRecovery() {
    setCheckingRecovery(true);
    setActionError("");
    try {
      setRecoveryStatus(await invoke<AntigravityStatus>("status_antigravity_activation"));
    } catch (error: unknown) {
      setRecoveryStatus(null);
      setActionError(storageError(error));
    } finally {
      setCheckingRecovery(false);
    }
  }

  function confirm(action: Operation, button: HTMLButtonElement) {
    actionButton.current = button;
    setAcknowledged(false);
    setActionError("");
    setConfirmation(action);
  }

  async function execute() {
    if (!confirmation || !acknowledged || operation || loading || error) return;
    const action = confirmation;
    const activation = result?.activation && { ...result.activation, ...recoveryStatus };
    if (!activation) return;
    setOperation(action);
    setActionError("");
    setActionFeedback("");
    try {
      const args = action === "apply"
        ? { token: activation.token, acknowledged: true }
        : action === "undo"
          ? { transactionId: activation.undoTransaction, acknowledged: true }
          : { acknowledged: true };
      await invoke((project ? projectCommands : codex ? codexCommands : antigravity ? antigravityCommands : commands)[action], project && action !== "recover" && action !== "release" && action !== "releaseDrift" ? { ...args, project: project.id } : args);
      setActionFeedback((codex || antigravity) && action === "release" ? "MCP ownership released. Pending file changes were recovered." : successMessages[action]);
      setConfirmation(null);
      setResult(null);
      previous.current = null;
      refresh();
    } catch (error: unknown) {
      setActionError(storageError(error));
      setConfirmation(null);
      // A failed apply consumes its token. Only a new preview can offer Apply again.
      if (result?.activation) setResult({ ...result, activation: { ...result.activation, token: null } });
    } finally {
      setOperation(null);
      setAcknowledged(false);
    }
  }

  const activation = result?.activation && { ...result.activation, ...recoveryStatus };
  const rows = result?.rows ?? [];
  const canApply = !!activation?.token && activation.blockers.length === 0 && !activation.recoveryRequired;
  const busy = loading || !!operation || checkingRecovery;

  return (
    <div className="profile-detail activation-preview" onKeyDown={(event) => {
      if (event.key === "Escape") { event.stopPropagation(); if (!operation && !confirmation) onClose(); }
    }}>
      <div className="profile-detail-heading">
        <div>
          <h2>Activation preview</h2>
          <p className="activation-profile" title={name}>{name} · {agentName}{project ? ` · ${project.name}` : ""}</p>
        </div>
        <div className="profile-actions">
          <Button variant="outline" disabled={busy} onClick={refresh}>
            <RefreshCw aria-hidden="true" className={loading ? "motion-safe:animate-spin" : undefined} />
            {loading && request > 0 ? "Refreshing…" : "Refresh preview"}
          </Button>
          <Button ref={closeButton} variant="outline" disabled={!!operation} onClick={onClose}>Close preview</Button>
        </div>
      </div>
      <p className="profile-notice">{project ? `Compare selected files with the Claude Code files in ${project.name}.` : `Compare selected files with your global ${agentName} setup.`} This preview changes no files.</p>
      <p role="status" aria-atomic="true" className="profile-status">{loading ? "Comparing selected files…" : feedback || (result ? (project ? "Project plan reviewed." : codex || antigravity ? `${agentName} plan reviewed.` : `${rows.length} selected ${rows.length === 1 ? "item" : "items"} reviewed.`) : "")}</p>
      {actionFeedback && <p role="status" className="activation-success">{actionFeedback}</p>}
      {actionError && <div role="alert" className="profile-error"><p>{actionError}</p><Button variant="outline" disabled={busy} onClick={refresh}>Refresh to retry</Button></div>}
      {error && <div role="alert" className="profile-error"><p>{error}</p><Button variant="outline" onClick={refresh}>Retry preview</Button></div>}
      {error && result && <p className="profile-notice">Refresh failed. Showing the previous result. Retry to check the current files.</p>}
      {result && <>
        {rows.length === 0 ? (project || codex || antigravity ? null : <p className="profile-notice">No library items selected. Close this preview and use Edit contents to select items.</p>) :
          <ul className="activation-rows" aria-label="Selected file comparisons">
            {rows.map((row) => <li key={`${row.kind}:${row.name}`}>
              <div className="activation-row-heading"><span className="library-name" title={row.name}>{row.name}</span><span className={`activation-status activation-${row.status}`}>{labels[row.status]}</span></div>
              <p className="activation-target">{row.target}</p>
              {row.reason && <p className="activation-reason">{reasons[row.reason]}</p>}
            </li>)}
          </ul>}
        {result.toolRulesDeferred === true && <p className="profile-notice">MCP tool rules are not compared yet.</p>}
        {activation ? <section className="activation-plan" aria-label="File activation">
          <h3>{agentName} files</h3>
          {antigravity && <p className="profile-notice">Antigravity activation is unavailable for profiles that contain skills. Remove skills from this profile to activate it.</p>}
          {antigravity && activation.blockers.some((blocker) => blocker.includes("without skills")) && <div className="profile-notice"><p>Check the existing Antigravity activation for recovery or undo. This does not activate this profile.</p><Button variant="outline" disabled={busy || !!error} onClick={() => { void checkRecovery(); }}>{checkingRecovery ? "Checking…" : "Check recovery status"}</Button>{recoveryStatus?.otherRecoveryRequired && <p>A different agent, project, or Antigravity root has a pending transaction. Open its recovery view to resolve it.</p>}{recoveryStatus && !recoveryStatus.otherRecoveryRequired && !recoveryStatus.undoTransaction && !recoveryStatus.recoveryRequired && !recoveryStatus.mcpRelease && <p>No recovery or undo is available.</p>}</div>}
          {antigravity && <p className="profile-notice">Antigravity config: <span className="activation-target">~/.gemini/config</span></p>}
          {codex && result.codexHome && <p className="profile-notice">Codex home: <span className="activation-target">{result.codexHome}</span>{result.codexHomeSource ? ` (${result.codexHomeSource === "environment" ? "CODEX_HOME environment variable" : result.codexHomeSource === "default" ? "default location" : result.codexHomeSource})` : ""}</p>}
          {!(antigravity && activation.blockers.some((blocker) => blocker.includes("without skills"))) && <p className="profile-notice">Active file profile: <span className="activation-profile">{activation.activeProfile ?? "None"}</span>. File copies, settings keys and MCP servers configure new {agentName} sessions.</p>}
          {activation.blockers.length > 0 && <ul className="activation-blockers">{activation.blockers.map((blocker, index) => <li key={index}>{blocker}</li>)}</ul>}
          {(activation.shadowing?.length ?? 0) > 0 && <>
            <h4>Shadowing</h4>
            <ul className="activation-blockers" aria-label="Shadowing warnings">{activation.shadowing?.map((warning) => <li key={warning}><TriangleAlert aria-hidden="true" className="inline size-4 align-text-bottom" /> {warning}</li>)}</ul>
            <p className="profile-notice">Claude Code ranks these items by scope. Warnings do not block the activation.</p>
          </>}
          {canApply && <>
            <h4>Planned file changes</h4>
            {activation.changes.length > 0 ? <ul className="activation-file-changes" aria-label="Planned file changes">{activation.changes.map((change) => <li key={change.target}><span className="activation-target">{change.target}</span><span>{({ create: "Create", replace: "Replace", restore: "Restore original", remove: "Remove managed file" })[change.action]}</span></li>)}</ul> : <p className="profile-notice">Files already match. Activation records this selection and its original baseline for later switches.</p>}
            <p className="profile-notice">{activation.managedFiles} {activation.managedFiles === 1 ? "file" : "files"} will be managed. Previously managed files outside this selection return to their original state. Other files remain untouched.</p>
            {activation.settings.length > 0 && <>
              <h4>Claude settings</h4>
              <ul className="activation-file-changes" aria-label="Planned settings changes">{activation.settings.map((row) => <li key={row.key}><span className="activation-target">{row.key}</span><span>{settingChange(row)}</span>{row.changedOutside && <span className="activation-reason">Changed outside Seiri</span>}</li>)}</ul>
              <p className="profile-notice">Only these keys in {project ? ".claude/settings.local.json of the project" : "~/.claude/settings.json"} change. Other settings remain untouched and are not shown.</p>
            </>}
            {activation.mcp.length > 0 && <>
              <h4>MCP servers</h4>
              <ul className="activation-file-changes" aria-label="Planned MCP changes">{activation.mcp.map((row) => <li key={row.name}><span className="activation-target">{row.name}</span><span>{mcpActions[row.action]}</span>{row.changedOutside && <span className="activation-reason">Changed outside Seiri</span>}</li>)}</ul>
              <p className="profile-notice">Only these entries in {codex ? "Codex config.toml · mcp_servers" : antigravity ? "Antigravity mcp_config.json · mcpServers" : project ? "~/.claude.json · projects.<project> · mcpServers" : "~/.claude.json · mcpServers"} change. Values are not shown. Other entries and keys remain untouched.</p>
            </>}
          </>}
          <div className="profile-actions activation-controls">
            {canApply && <Button disabled={busy || !!error} onClick={(event) => confirm("apply", event.currentTarget)}>Activate file profile</Button>}
            {activation.undoTransaction && !activation.recoveryRequired && <Button variant="outline" disabled={busy || !!error} onClick={(event) => confirm("undo", event.currentTarget)}>Undo activation</Button>}
            {activation.recoveryRequired && <Button variant="outline" disabled={busy || !!error} onClick={(event) => confirm("recover", event.currentTarget)}>Recover activation</Button>}
            {project && (activation.recoveryRequired || activation.undoTransaction) && <Button variant="outline" disabled={busy || !!error} onClick={() => setReleasing(true)}>Release project</Button>}
            {codex && activation.mcpDriftRelease && <Button variant="outline" disabled={busy || !!error} onClick={(event) => confirm("releaseDrift", event.currentTarget)}>Release changed Codex MCP ownership</Button>}
            {activation.mcpRelease && <Button variant="outline" disabled={busy || !!error} onClick={(event) => confirm("release", event.currentTarget)}>Release MCP ownership</Button>}
          </div>
          <p className="profile-notice" role={activation.runningSessions > 0 || activation.sessionsUnverified ? "alert" : undefined}>
            {codex || antigravity ? `Close ${agentName} sessions and stop external editing before applying, undoing or recovering files.` : activation.runningSessions > 0
              ? `${activation.runningSessions} Claude Code ${activation.runningSessions === 1 ? "session is" : "sessions are"} running. Running sessions keep their current files; close them before applying, undoing or recovering files.`
              : activation.sessionsUnverified
                ? "Seiri could not verify whether Claude Code sessions are running. Close them and stop external editing before applying, undoing or recovering files."
                : "No running Claude Code session found. Stop external editing before applying, undoing or recovering files."}
          </p>
        </section> : <p className="profile-notice">Unselected files are outside this comparison. Session status appears once a profile can be activated.</p>}
      </>}
      {project && <ReleaseDialog project={project} open={releasing} onClose={() => setReleasing(false)} onReleased={() => {
        setReleasing(false);
        setActionFeedback("Project released. Seiri no longer manages its files.");
        setResult(null);
        previous.current = null;
        refresh();
      }} />}
      <dialog ref={dialog} className="activation-dialog" aria-labelledby="activation-confirm-title" aria-describedby="activation-confirm-description" onCancel={(event) => {
        event.preventDefault();
        if (!operation) { setConfirmation(null); setAcknowledged(false); }
      }} onKeyDown={(event) => { if (event.key === "Escape") event.stopPropagation(); }}>
            <h2 id="activation-confirm-title" className="activation-dialog-title">{confirmation ? operationLabels[confirmation] : "File activation"}</h2>
            <p id="activation-confirm-description" className="profile-notice">{confirmation === "apply"
              ? `Apply the reviewed file changes for “${name}”? A backup will preserve the current files and active profile.`
              : confirmation === "undo"
                ? antigravity ? "Undo the last Antigravity activation for this setup? This restores the files and active profile from before that activation. Undo creates its own backup." : "Restore the files and active profile from before the last activation? Undo creates its own backup."
                : confirmation === "releaseDrift"
                  ? "Release ownership of the changed Codex MCP block? Its current contents remain unchanged."
                  : confirmation === "release"
                  ? codex || antigravity ? "Use this only when the MCP backup key is lost. The servers that Seiri wrote stay as your own entries. Pending file changes may be rolled back. Old MCP backups stay unreadable." : "Use this only when the MCP backup key is lost. ~/.claude.json stays as it is, and the servers that Seiri wrote stay as your own entries. Other pending file changes are rolled back. Old MCP backups stay unreadable."
                  : "Resolve the pending transaction from its local backup? Incomplete writes are rolled back; completed writes are retained."}</p>
            {confirmation === "apply" && activation && <dl className="activation-confirm-facts">
              <div><dt>Profile</dt><dd>{activation.activeProfile ?? "None"} → {name}</dd></div>
              <div><dt>Files to change</dt><dd>{activation.changes.length}</dd></div>
            </dl>}
            <p className="activation-session-warning">{confirmation === "release" ? "Close all Claude Code, Codex and Antigravity sessions and stop external editing before continuing. Pending file changes in any agent or project may be rolled back." : `Running ${agentName} sessions keep their existing context. Close them and stop external edits before continuing.`}</p>
            <label className="activation-ack"><input type="checkbox" checked={acknowledged} disabled={!!operation} onChange={(event) => setAcknowledged(event.target.checked)} />{confirmation === "release" ? "I have closed all Claude Code, Codex and Antigravity sessions and stopped external editing." : `I have closed ${agentName} sessions and stopped external editing.`}</label>
            <p role="status" className="profile-status">{operation ? "Updating files and backup state…" : ""}</p>
            <div className="profile-actions activation-controls">
              <Button variant="outline" autoFocus disabled={!!operation} onClick={() => { setConfirmation(null); setAcknowledged(false); }}>Cancel</Button>
              <Button disabled={!acknowledged || busy || !!error} onClick={() => { void execute(); }}>{operation ? "Working…" : confirmation ? operationLabels[confirmation] : "Continue"}</Button>
            </div>
      </dialog>
    </div>
  );
}
