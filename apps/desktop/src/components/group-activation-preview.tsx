import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";
import { RefreshCw } from "lucide-react";
import { Button } from "@/components/ui/button";
import { storageError } from "@/lib/profiles";
import { agentLabel, groupAgents, groupMessages } from "@/lib/group-activation";

interface GroupPreview {
  profile: string;
  activation: {
    token: string | null;
    recoveryRequired: boolean;
    blockers: string[];
    changes: { target: string; action: "create" | "replace" | "restore" | "remove" }[];
    mcp: { name: string; action: "add" | "replace" | "unchanged" | "restore" | "remove" | "released"; changedOutside: boolean }[];
    managedFiles: number;
  };
}
interface GroupStatus { pending: boolean; undoable: boolean; released: boolean; releaseRequired: boolean }
type Operation = "apply" | "undo" | "recover" | "release";

const operationLabels = { apply: "Activate file profile", undo: "Undo activation", recover: "Recover activation", release: "Release MCP ownership" } satisfies Record<Operation, string>;
const commands = { apply: "apply_group_activation", undo: "undo_group_activation", recover: "recover_group_activation", release: "release_mcp_ownership" } satisfies Record<Operation, string>;
const successMessages = {
  apply: "File profile activated for every selected agent. A local backup was saved.",
  undo: "Group activation undone. Previous files and active profiles restored.",
  recover: "Group recovery completed. Review the refreshed state.",
  release: "MCP ownership released. Pending file changes of the group were recovered.",
} satisfies Record<Operation, string>;
const mcpActions = { add: "Add", replace: "Replace current entry", unchanged: "Unchanged", restore: "Restore original entry", remove: "Remove (not set before)", released: "Keep current entry" };

export function GroupActivationPreview({ name, targets, onClose }: { name: string; targets: string[]; onClose: () => void }) {
  const agents = groupAgents(targets);
  const agentNames = agents.map(agentLabel).join(", ");
  const [request, setRequest] = useState(0);
  const [preview, setPreview] = useState<GroupPreview | null>(null);
  const [status, setStatus] = useState<GroupStatus | null>(null);
  const [error, setError] = useState("");
  const [statusError, setStatusError] = useState("");
  const [loading, setLoading] = useState(true);
  const [confirmation, setConfirmation] = useState<Operation | null>(null);
  const [operation, setOperation] = useState<Operation | null>(null);
  const [acknowledged, setAcknowledged] = useState(false);
  const [actionFeedback, setActionFeedback] = useState("");
  const [actionError, setActionError] = useState("");
  const [hint, setHint] = useState("");
  const dialog = useRef<HTMLDialogElement>(null);
  const closeButton = useRef<HTMLButtonElement>(null);
  const actionButton = useRef<HTMLButtonElement | null>(null);

  useEffect(() => { closeButton.current?.focus(); }, []);
  useEffect(() => {
    if (confirmation && !dialog.current?.open) dialog.current?.showModal();
    if (!confirmation && dialog.current?.open) {
      dialog.current.close();
      (actionButton.current?.isConnected ? actionButton.current : closeButton.current)?.focus();
    }
  }, [confirmation]);
  useEffect(() => {
    let cancelled = false;
    invoke<GroupStatus>("status_group_activation")
      .then((value) => { if (!cancelled) setStatus(value); })
      .catch((reason: unknown) => { if (!cancelled) { setStatus(null); setStatusError(storageError(reason)); } });
    invoke<GroupPreview>("preview_group_activation", { name })
      .then((value) => { if (!cancelled) { setPreview(value); setLoading(false); } })
      .catch((reason: unknown) => { if (!cancelled) { setError(storageError(reason)); setLoading(false); } });
    return () => { cancelled = true; };
  }, [name, request]);

  function refresh() {
    setLoading(true);
    setError("");
    setStatusError("");
    setPreview(null);
    setStatus(null);
    setRequest((value) => value + 1);
  }
  function confirm(action: Operation, button: HTMLButtonElement) {
    actionButton.current = button;
    setAcknowledged(false);
    setActionError("");
    setHint("");
    setConfirmation(action);
  }
  async function execute() {
    if (!confirmation || !acknowledged || operation || loading) return;
    const action = confirmation;
    setOperation(action);
    setActionError("");
    setActionFeedback("");
    setHint("");
    try {
      await invoke(commands[action], action === "apply" ? { token: preview?.activation.token, acknowledged: true } : { acknowledged: true });
      setActionFeedback(successMessages[action]);
      setConfirmation(null);
      refresh();
    } catch (reason: unknown) {
      setActionError(storageError(reason));
      setHint(groupMessages.failed[action] ?? "");
      setConfirmation(null);
      // A failed apply consumes its token. Only a new preview can offer Apply again.
      if (preview) setPreview({ ...preview, activation: { ...preview.activation, token: null } });
    } finally {
      setOperation(null);
      setAcknowledged(false);
    }
  }

  const activation = preview?.activation;
  const pending = !!status?.pending || !!activation?.recoveryRequired;
  // Activate needs a known status, so a pending group or an unread status cannot be missed.
  const canApply = !!activation?.token && activation.blockers.length === 0 && !pending && !!status && !statusError;
  const busy = loading || !!operation;

  return (
    <div className="profile-detail activation-preview" onKeyDown={(event) => {
      if (event.key === "Escape") { event.stopPropagation(); if (!operation && !confirmation) onClose(); }
    }}>
      <div className="profile-detail-heading">
        <div>
          <h2>Activation preview</h2>
          <p className="activation-profile" title={name}>{name} · {agentNames}</p>
        </div>
        <div className="profile-actions">
          <Button variant="outline" disabled={busy} onClick={refresh}>
            <RefreshCw aria-hidden="true" className={loading ? "motion-safe:animate-spin" : undefined} />
            {loading && request > 0 ? "Refreshing…" : "Refresh preview"}
          </Button>
          <Button ref={closeButton} variant="outline" disabled={!!operation} onClick={onClose}>Close preview</Button>
        </div>
      </div>
      <p className="profile-notice">Compare the selected files with your global {agentNames} setups. This preview changes no files.</p>
      <p role="status" aria-atomic="true" className="profile-status">{loading ? "Comparing selected files…" : activation ? "Group plan reviewed." : ""}</p>
      {actionFeedback && <p role="status" className="activation-success">{actionFeedback}</p>}
      {actionError && <div role="alert" className="profile-error"><p>{actionError}</p>{hint && <p>{hint}</p>}<Button variant="outline" disabled={busy} onClick={refresh}>Refresh to retry</Button></div>}
      {error && <div role="alert" className="profile-error"><p>{error}</p><Button variant="outline" onClick={refresh}>Retry preview</Button></div>}
      {statusError && <div role="alert" className="profile-error"><p>{statusError}</p></div>}
      {activation && <section className="activation-plan" aria-label="Group activation">
        <h3>Participating agents</h3>
        <ul className="activation-file-changes" aria-label="Participating agents">{agents.map((agent) => <li key={agent}><span className="activation-target">{agentLabel(agent)}</span></li>)}</ul>
        <p className="profile-notice">{groupMessages.scope}</p>
        {status?.pending && <p className="profile-notice" role="alert">{groupMessages.pending}</p>}
        {status?.released && !status.pending && <p className="profile-notice">{groupMessages.released}</p>}
        {activation.blockers.length > 0 && <ul className="activation-blockers">{activation.blockers.map((blocker, index) => <li key={index}>{blocker}</li>)}</ul>}
        {canApply && <>
          <h4>Planned file changes</h4>
          {activation.changes.length > 0 ? <ul className="activation-file-changes" aria-label="Planned file changes">{activation.changes.map((change) => <li key={change.target}><span className="activation-target">{change.target}</span><span>{({ create: "Create", replace: "Replace", restore: "Restore original", remove: "Remove managed file" })[change.action]}</span></li>)}</ul> : <p className="profile-notice">Files already match. Activation records this selection and its original baseline for later switches.</p>}
          <p className="profile-notice">{activation.managedFiles} {activation.managedFiles === 1 ? "file" : "files"} will be managed. Other files remain untouched.</p>
          {activation.mcp.length > 0 && <>
            <h4>MCP servers</h4>
            <ul className="activation-file-changes" aria-label="Planned MCP changes">{activation.mcp.map((row) => <li key={row.name}><span className="activation-target">{row.name}</span><span>{mcpActions[row.action]}</span>{row.changedOutside && <span className="activation-reason">Changed outside Seiri</span>}</li>)}</ul>
            <p className="profile-notice">Only these entries in the MCP configs of the selected agents change. Values are not shown. Other entries and keys remain untouched.</p>
          </>}
        </>}
        <div className="profile-actions activation-controls">
          {canApply && <Button disabled={busy} onClick={(event) => confirm("apply", event.currentTarget)}>Activate file profile</Button>}
          {status?.undoable && !pending && <Button variant="outline" disabled={busy} onClick={(event) => confirm("undo", event.currentTarget)}>Undo activation</Button>}
          {status?.pending && <Button variant="outline" disabled={busy} onClick={(event) => confirm("recover", event.currentTarget)}>Recover activation</Button>}
          {status?.releaseRequired && <Button variant="outline" disabled={busy} onClick={(event) => confirm("release", event.currentTarget)}>Release MCP ownership</Button>}
        </div>
        <p className="profile-notice">Close {agentNames} sessions and stop external editing before applying, undoing or recovering files.</p>
      </section>}
      <dialog ref={dialog} className="activation-dialog" aria-labelledby="activation-confirm-title" aria-describedby="activation-confirm-description" onCancel={(event) => {
        event.preventDefault();
        if (!operation) { setConfirmation(null); setAcknowledged(false); }
      }} onKeyDown={(event) => { if (event.key === "Escape") event.stopPropagation(); }}>
        <h2 id="activation-confirm-title" className="activation-dialog-title">{confirmation ? operationLabels[confirmation] : "File activation"}</h2>
        <p id="activation-confirm-description" className="profile-notice">{confirmation ? groupMessages.confirm(confirmation, name) : ""}</p>
        <p className="activation-session-warning">Running sessions keep their existing context. Close all {agentNames} sessions and stop external edits before continuing.</p>
        <label className="activation-ack"><input type="checkbox" checked={acknowledged} disabled={!!operation} onChange={(event) => setAcknowledged(event.target.checked)} />I have closed {agentNames} sessions and stopped external editing.</label>
        <p role="status" className="profile-status">{operation ? "Updating files and backup state…" : ""}</p>
        <div className="profile-actions activation-controls">
          <Button variant="outline" autoFocus disabled={!!operation} onClick={() => { setConfirmation(null); setAcknowledged(false); }}>Cancel</Button>
          <Button disabled={!acknowledged || busy} onClick={() => { void execute(); }}>{operation ? "Working…" : confirmation ? operationLabels[confirmation] : "Continue"}</Button>
        </div>
      </dialog>
    </div>
  );
}
