import { useEffect, useLayoutEffect, useRef, useState, type FormEvent } from "react";
import { CircleX, Layers3, Plus, ShieldCheck } from "lucide-react";
import { Button } from "@/components/ui/button";
import { ProfileEditor } from "@/components/profile-editor";
import { ActivationPreview } from "@/components/activation-preview";
import { GroupActivationPreview } from "@/components/group-activation-preview";
import { isGroupProfile } from "@/lib/group-activation";
import type { LibraryModel } from "@/lib/library";
import {
  formatTokens,
  storageError,
  useEstimate,
  useTokenEstimate,
  type EstimateState,
  type ProfileAction,
  type ProfilesModel,
} from "@/lib/profiles";

/** A registered project whose profiles this view shows (ADR 0027). */
export interface ProjectScope {
  id: string;
  name: string;
  /** Name of the active global profile, for the token sum. */
  globalProfile: string | null;
}

function ProjectTokens({ project, state }: { project: ProjectScope; state: EstimateState }) {
  const global = useEstimate(project.globalProfile, "global", undefined);
  if (state.status !== "ready") return <dd>{state.status === "loading" ? "Calculating…" : "Not available."}</dd>;
  const own = state.estimate.startup;
  if (!project.globalProfile) return <dd>Project {formatTokens(own)} · No active global profile · Total {formatTokens(own)}</dd>;
  if (global.status !== "ready") return <dd>Project {formatTokens(own)} · Global {global.status === "loading" ? "calculating…" : "not available"} ({project.globalProfile})</dd>;
  const other = global.estimate.startup;
  return <dd>Project {formatTokens(own)} · Global {formatTokens(other)} ({project.globalProfile}) · Total {formatTokens(own + other)}</dd>;
}

function EstimateFacts({ state }: { state: EstimateState }) {
  if (state.status === "loading") return <dd>Calculating…</dd>;
  if (state.status === "failed") return <dd>Not available. Reload profiles to retry.</dd>;
  const { startup, onCall, mcpServers, missing } = state.estimate;
  return (
    <dd>
      <span>{formatTokens(startup)} at session start</span>
      <br />
      <span>{formatTokens(onCall)} when skills are called</span>
      <br />
      <span>Calibrated on two small fixtures: 3 characters per token.</span>
      {mcpServers > 0 && (
        <>
          <br />
          <span>MCP tool schemas are not counted.</span>
        </>
      )}
      {missing > 0 && (
        <>
          <br />
          <span>{missing} selected {missing === 1 ? "item is" : "items are"} missing from the library.</span>
        </>
      )}
    </dd>
  );
}

export function Profiles({
  model,
  library,
  project,
  onEditingChange,
  initialPreview,
  initialCreate,
  onInitialConsumed,
}: {
  model: ProfilesModel;
  project?: ProjectScope;
  library: LibraryModel;
  onEditingChange: (editing: boolean) => void;
  /** Profile whose activation preview opens at mount, for a tray request. */
  initialPreview?: string;
  /** Opens the new-profile form at mount, for the command palette. */
  initialCreate?: boolean;
  /** Called once after mount, so the caller can drop a one-shot initial request. */
  onInitialConsumed?: () => void;
}) {
  useEffect(() => onInitialConsumed?.(), []); // eslint-disable-line react-hooks/exhaustive-deps -- once per mount
  const [editingName, setEditingName] = useState<string | null>(null);
  const [previewName, setPreviewName] = useState<string | null>(initialPreview ?? null);
  const previewButton = useRef<HTMLButtonElement>(null);
  const restorePreviewFocus = useRef(false);
  const [form, setForm] = useState<{
    action: ProfileAction;
    source?: string;
  } | null>(initialCreate ? { action: "create" } : null);
  const [name, setName] = useState("");
  const [error, setError] = useState("");
  const [message, setMessage] = useState("");
  const newButton = useRef<HTMLButtonElement>(null);
  const nameInput = useRef<HTMLInputElement>(null);
  const restoreFocus = useRef(false);
  const { selected, loading, saving, available, loadError } = model;
  const estimate = useTokenEstimate(available ? selected : null, project?.id);
  const Heading = project ? "h2" : "h1";
  const busy = loading || saving;
  const previewTargets = model.profiles.find((profile) => profile.name === previewName)?.targets;
  const canPreview = (targets: string[]) => isGroupProfile(targets) ? !project : targets.length === 1 && (targets[0] === "claude" || (!project && (targets[0] === "codex" || targets[0] === "antigravity")));

  useLayoutEffect(() => {
    if (!previewName && restorePreviewFocus.current) {
      restorePreviewFocus.current = false;
      previewButton.current?.focus();
    }
    if (!form && !editingName && !busy && restoreFocus.current) {
      restoreFocus.current = false;
      newButton.current?.focus();
    }
    if (error && !saving) nameInput.current?.focus();
  }, [form, editingName, previewName, busy, error, saving]);

  function open(action: ProfileAction) {
    onEditingChange(true);
    setForm({ action, source: selected?.name });
    setName(action === "rename" ? (selected?.name ?? "") : "");
    setError("");
    setMessage("");
  }
  function close() {
    onEditingChange(false);
    restoreFocus.current = true;
    setForm(null);
    setError("");
  }
  function closeEditor() {
    restoreFocus.current = true;
    setEditingName(null);
    onEditingChange(false);
  }
  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!form || busy) return;
    setError("");
    try {
      const saved = await model.save(form.action, name, form.source);
      setMessage(`Profile "${saved.name}" saved locally.`);
      close();
    } catch (error) {
      setError(storageError(error));
    }
  }
  const title =
    form?.action === "rename"
      ? "Rename profile"
      : form?.action === "duplicate"
        ? "Duplicate profile"
        : "New profile";

  return (
    <>
      <div className="page-heading">
        <div>
          <Heading>{project ? "Project profiles" : "Profiles"}</Heading>
          <p>{project ? "Personal Claude Code setups for this project folder." : "Skills, MCP servers and instructions, organized by task."}</p>
        </div>
        <Button
          ref={newButton}
          disabled={
            !available || busy || !!loadError || !!form || !!editingName || !!previewName
          }
          onClick={() => open("create")}
        >
          <Plus aria-hidden="true" />
          New profile
        </Button>
      </div>
      <div className="profile-toolbar">
        <span className="count-label">
          {model.profiles.length}{" "}
          {model.profiles.length === 1 ? "profile" : "profiles"}
        </span>
        {available && (
          <Button
            variant="ghost"
            disabled={busy || !!form || !!editingName || !!previewName}
            onClick={model.reload}
          >
            Reload profiles
          </Button>
        )}
      </div>
      <p role="status" className="profile-status">
        {loading ? "Loading profiles…" : message}
      </p>
      {!available && (
        <p className="profile-notice">
          Open the desktop app to save profiles. Browser preview has no access
          to local profiles.
        </p>
      )}
      {loadError && (
        <div className="profile-error" role="alert">
          <CircleX aria-hidden="true" />
          <div>
            <strong>Profiles could not be loaded</strong>
            <p>{loadError}</p>
            <Button variant="outline" onClick={model.reload}>
              Retry
            </Button>
          </div>
        </div>
      )}
      {model.skipped > 0 && (
        <p className="profile-notice" role="status">
          {model.skipped} profile{" "}
          {model.skipped === 1 ? "file was" : "files were"} skipped. Check
          invalid files or links in {project ? `~/.seiri/projects/${project.id}/profiles` : "~/.seiri/profiles"}, then reload.
        </p>
      )}
      <section
        className="profile-region"
        aria-label={project ? "Project profiles" : "Profiles"}
        tabIndex={0}
        aria-busy={busy}
      >
        {editingName ? (
          <ProfileEditor
            name={editingName}
            project={project?.id}
            library={library}
            onClose={closeEditor}
            onSaved={(summary) => {
              model.update(summary);
              setMessage(`Profile "${summary.name}" saved locally.`);
              closeEditor();
            }}
          />
        ) : form ? (
          <form
            className="profile-form"
            onSubmit={submit}
            aria-labelledby="profile-form-title"
            onKeyDown={(event) => {
              if (event.key === "Escape" && !saving) {
                event.preventDefault();
                close();
              }
              if ((event.ctrlKey || event.metaKey) && event.key === "s") {
                event.preventDefault();
                event.currentTarget.requestSubmit();
              }
            }}
          >
            <h2 id="profile-form-title">{title}</h2>
            {form.action !== "create" && (
              <p className="profile-source">
                From <span title={form.source}>{form.source}</span>
              </p>
            )}
            <label htmlFor="profile-name">Name</label>
            <input
              ref={nameInput}
              id="profile-name"
              autoFocus
              autoComplete="off"
              spellCheck={false}
              required
              minLength={1}
              maxLength={64}
              pattern="[a-z0-9][a-z0-9._\-]*"
              value={name}
              disabled={saving}
              onChange={(event) => setName(event.target.value)}
              aria-invalid={!!error}
              aria-describedby={`profile-name-help${error ? " profile-save-error" : ""}`}
            />
            <p id="profile-name-help" className="field-help">
              Use lowercase letters, digits, dots, hyphens or underscores. Start
              with a letter or digit. Avoid device names and trailing dots.
            </p>
            <p className="profile-notice">
              {form.action === "create"
                ? "Creates an empty global profile for Claude Code."
                : form.action === "rename"
                  ? "The original file is backed up before renaming."
                  : "Keeps the original profile and its settings."}
            </p>
            {error && (
              <div
                id="profile-save-error"
                role="alert"
                className="profile-error"
              >
                <CircleX aria-hidden="true" />
                <p>{error}</p>
              </div>
            )}
            <div className="profile-actions">
              <Button
                type="button"
                variant="outline"
                disabled={saving}
                onClick={close}
              >
                Cancel
              </Button>
              <Button type="submit" disabled={saving}>
                {saving ? "Saving…" : "Save profile"}
              </Button>
            </div>
          </form>
        ) : loading ? (
          <div className="empty-state">
            <p>Loading local profiles…</p>
          </div>
        ) : loadError ? (
          <div className="empty-state">
            <h2>Profile storage unavailable</h2>
            <p>Retry loading before you change a profile.</p>
          </div>
        ) : previewName && (!previewTargets || !canPreview(previewTargets)) ? (
          <div className="empty-state"><p>Activation is unavailable for these target agents.</p><Button onClick={() => { setPreviewName(null); onEditingChange(false); }}>Close</Button></div>
        ) : previewName && previewTargets && isGroupProfile(previewTargets) ? (
          <GroupActivationPreview name={previewName} targets={previewTargets} onClose={() => {
            restorePreviewFocus.current = true;
            setPreviewName(null);
            onEditingChange(false);
          }} />
        ) : previewName ? (
          <ActivationPreview name={previewName} project={project} agent={previewTargets?.[0] === "codex" ? "codex" : previewTargets?.[0] === "antigravity" ? "antigravity" : "claude"} onClose={() => {
            restorePreviewFocus.current = true;
            setPreviewName(null);
            onEditingChange(false);
          }} />
        ) : selected ? (
          <div className="profile-detail">
            <div className="profile-detail-heading">
              <div>
                <h2 title={selected.name}>{selected.name}</h2>
                <p>{project ? `Project profile · ${project.name}` : "Global profile"} · Saved locally</p>
              </div>
              <div className="profile-actions">
                <Button
                  ref={previewButton}
                  variant="outline"
                  disabled={busy || !canPreview(selected.targets)}
                  onClick={() => {
                    setMessage("");
                    setPreviewName(selected.name);
                    onEditingChange(true);
                  }}
                >
                  Preview activation
                </Button>
                <Button
                  variant="outline"
                  disabled={busy}
                  onClick={() => {
                    setMessage("");
                    setEditingName(selected.name);
                    onEditingChange(true);
                  }}
                >
                  Edit contents
                </Button>
                <Button
                  variant="outline"
                  disabled={busy}
                  onClick={() => open("rename")}
                >
                  Rename
                </Button>
                <Button
                  variant="outline"
                  disabled={busy}
                  onClick={() => open("duplicate")}
                >
                  Duplicate
                </Button>
              </div>
            </div>
            {!canPreview(selected.targets) && <p className="profile-notice">Activation is unavailable for these target agents.</p>}
            <dl className="profile-facts">
              <div>
                <dt>Target agents</dt>
                <dd>
                  {selected.targets
                    .map(
                      (target) =>
                        ({
                          claude: "Claude Code",
                          codex: "Codex",
                          antigravity: "Antigravity",
                        })[target] ?? target,
                    )
                    .join(", ")}
                </dd>
              </div>
              <div>
                <dt>Skills</dt>
                <dd>{selected.skills}</dd>
              </div>
              <div>
                <dt>Subagents</dt>
                <dd>{selected.agents}</dd>
              </div>
              <div>
                <dt>Commands</dt>
                <dd>{selected.commands}</dd>
              </div>
              <div>
                <dt>MCP servers</dt>
                <dd>{selected.mcp}</dd>
              </div>
              <div>
                <dt>Instructions</dt>
                <dd>{selected.instructions}</dd>
              </div>
              <div>
                <dt>Token estimate</dt>
                <EstimateFacts state={estimate} />
              </div>
              {project && <div>
                <dt>Session start with global</dt>
                <ProjectTokens project={project} state={estimate} />
              </div>}
            </dl>
            <p className="profile-notice">
              Edit contents to select library items. Preview activation to review
              and apply supported file profiles.
            </p>
          </div>
        ) : (
          <div className="empty-state">
            <Layers3 className="empty-icon" aria-hidden="true" />
            <h2>No profiles yet</h2>
            <p>Keep a separate agent setup for each kind of work.</p>
            {available && (
              <Button disabled={busy} onClick={() => open("create")}>
                Create profile
              </Button>
            )}
          </div>
        )}
        <div className="privacy-note">
          <ShieldCheck aria-hidden="true" />
          <p>
            Profiles stay on this device. Saving a profile does not change your
            agent configuration.
          </p>
        </div>
      </section>
    </>
  );
}
