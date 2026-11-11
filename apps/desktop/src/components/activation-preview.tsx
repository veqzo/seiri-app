import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";
import { RefreshCw } from "lucide-react";
import { Button } from "@/components/ui/button";
import { storageError } from "@/lib/profiles";

interface Preview {
  profile: string;
  rows: {
    kind: string;
    name: string;
    target: string;
    status: "create" | "unchanged" | "replace" | "blocked" | "deferred";
    reason: "sourceUnavailable" | "targetUnavailable" | "instructionSections" | "mcpWriterPending" | null;
  }[];
  settingsDeferred: boolean;
  toolRulesDeferred: boolean;
}
const labels = {
  create: "Would create",
  unchanged: "Unchanged",
  replace: "Would replace",
  blocked: "Blocked",
  deferred: "Not supported yet",
};
const reasons = {
  sourceUnavailable: "Library item is missing, unreadable or unsafe. Check the item and refresh.",
  targetUnavailable: "Target is unreadable or unsafe. Check the target and refresh.",
  instructionSections: "Agent-specific instruction sections need a supported conversion.",
  mcpWriterPending: "MCP activation is not available yet. Protected values were not accessed.",
};

export function ActivationPreview({ name, onClose }: { name: string; onClose: () => void }) {
  const [request, setRequest] = useState(0);
  const [result, setResult] = useState<Preview | null>(null);
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(true);
  const [feedback, setFeedback] = useState("");
  const previous = useRef<Preview | null>(null);
  const closeButton = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    closeButton.current?.focus();
  }, []);

  useEffect(() => {
    let cancelled = false;
    Promise.all([
      invoke<Preview>("preview_profile_activation", { name }),
      new Promise<void>((resolve) => setTimeout(resolve, request > 0 ? 350 : 0)),
    ])
      .then(([result]) => {
        if (cancelled) return;
        if (request > 0) {
          setFeedback(previous.current && JSON.stringify(previous.current) === JSON.stringify(result)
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
  }, [name, request]);

  function refresh() {
    setLoading(true);
    setFeedback("");
    setError("");
    setRequest((value) => value + 1);
  }

  return (
    <div className="profile-detail activation-preview" onKeyDown={(event) => {
      if (event.key === "Escape") { event.stopPropagation(); onClose(); }
    }}>
      <div className="profile-detail-heading">
        <div>
          <h2>Activation preview</h2>
          <p className="activation-profile" title={name}>{name} · Claude Code</p>
        </div>
        <div className="profile-actions">
          <Button variant="outline" disabled={loading} onClick={refresh}>
            <RefreshCw aria-hidden="true" className={loading ? "motion-safe:animate-spin" : undefined} />
            {loading && request > 0 ? "Refreshing…" : "Refresh preview"}
          </Button>
          <Button ref={closeButton} variant="outline" onClick={onClose}>Close preview</Button>
        </div>
      </div>
      <p className="profile-notice">Compare selected files with your global Claude Code setup. This preview changes no files.</p>
      <p role="status" aria-atomic="true" className="profile-status">{loading ? "Comparing selected files…" : feedback || (result ? `${result.rows.length} selected ${result.rows.length === 1 ? "item" : "items"} reviewed.` : "")}</p>
      {error && <div role="alert" className="profile-error"><p>{error}</p><Button variant="outline" onClick={refresh}>Retry preview</Button></div>}
      {error && result && <p className="profile-notice">Refresh failed. Showing the previous result. Retry to check the current files.</p>}
      {result && <>
        {result.rows.length === 0 ? <p className="profile-notice">No library items selected. Close this preview and use Edit contents to select items.</p> :
          <ul className="activation-rows" aria-label="Selected file comparisons">
            {result.rows.map((row) => <li key={`${row.kind}:${row.name}`}>
              <div className="activation-row-heading"><span className="library-name" title={row.name}>{row.name}</span><span className={`activation-status activation-${row.status}`}>{labels[row.status]}</span></div>
              <p className="activation-target">{row.target}</p>
              {row.reason && <p className="activation-reason">{reasons[row.reason]}</p>}
            </li>)}
          </ul>}
        {(result.settingsDeferred || result.toolRulesDeferred) && <p className="profile-notice">{[result.settingsDeferred && "Settings overlays", result.toolRulesDeferred && "MCP tool rules"].filter(Boolean).join(" and ")} are not compared yet.</p>}
        <p className="profile-notice">Unselected files are outside this comparison. Running sessions are not checked. Activation, backup and undo are not available yet.</p>
      </>}
    </div>
  );
}
