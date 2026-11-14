import { useState } from "react";
import { CircleX, FolderOpen, LockKeyhole } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  standardProfile,
  useFirstRunImport,
  type Setup,
  type Step,
} from "@/lib/first-run";

const rootPill = {
  present: { label: "found", tone: "found" },
  missing: { label: "missing", tone: "missing" },
  rejected: { label: "blocked", tone: "missing" },
} as const;

const stepText: Record<Step, string> = {
  files: "Importing files from ~/.claude…",
  mcp: "Importing MCP servers into the OS keyring…",
  create: `Creating the profile ${standardProfile}…`,
  references: `Adding all library items to ${standardProfile}…`,
};

const plural = (count: number, one: string, many = `${one}s`) =>
  `${count} ${count === 1 ? one : many}`;

function counts(setup: Setup) {
  return [
    setup.instructions > 0 ? "CLAUDE.md" : "no CLAUDE.md",
    plural(setup.skills, "skill"),
    plural(setup.agents, "subagent"),
    plural(setup.commands, "command"),
  ].join(" · ");
}

const journey = [
  { title: "Review import", detail: "Choose what Seiri copies into its library." },
  { title: "Set up sync", detail: "Later. Sync is not part of this version." },
  { title: "Activate first profile", detail: `Preview ${standardProfile}, then activate it.` },
];

export function FirstRun({
  setup,
  onImported,
  onSkip,
}: {
  setup: Setup;
  onImported: () => void;
  onSkip: () => void;
}) {
  const found = setup.root === "present";
  const [files, setFiles] = useState(found);
  const [mcp, setMcp] = useState(found);
  const { state, start } = useFirstRunImport({ files, mcp }, onImported);
  const busy = state.status === "running" || state.status === "done";
  const pill = rootPill[setup.root];
  return (
    <>
      <aside className="welcome-panel" aria-label="Welcome">
        <h1>
          {found ? "Welcome. We found your setup." : "Welcome to Seiri."}
        </h1>
        <p className="welcome-text">
          Seiri copies your Claude Code skills, subagents, commands and
          instructions into a local library and builds profiles from them.
          The import only reads ~/.claude and ~/.claude.json. They change only
          when you activate a profile.
        </p>
        <ol className="welcome-steps">
          {journey.map((step, index) => (
            <li key={step.title} aria-current={index === 0 ? "step" : undefined}>
              <span className="welcome-marker" aria-hidden="true">
                {index + 1}
              </span>
              <div>
                <strong>{step.title}</strong>
                <p>{step.detail}</p>
              </div>
            </li>
          ))}
        </ol>
        <p className="welcome-privacy">
          <LockKeyhole aria-hidden="true" />
          Everything stays on your device. No account, no telemetry.
        </p>
      </aside>

      <main id="main" tabIndex={-1} className="first-run">
        <h2 className="first-run-heading">Found setups</h2>
        <ul className="setup-list" aria-label="Found setups">
          <li className="setup-row">
            <input
              id="setup-claude"
              type="checkbox"
              checked={files}
              disabled={!found || busy}
              onChange={(event) => setFiles(event.target.checked)}
            />
            <span className="setup-icon" aria-hidden="true">
              <FolderOpen />
            </span>
            <div className="setup-text">
              <label htmlFor="setup-claude">Claude Code</label>
              <span className="setup-path">~/.claude</span>
              {found && <span className="setup-counts">{counts(setup)}</span>}
              {!setup.binary && (
                <span className="setup-note">
                  The claude binary is not in PATH.
                </span>
              )}
              {setup.issues > 0 && (
                <span className="setup-note">
                  {plural(setup.issues, "entry", "entries")}{" "}
                  skipped. Open Doctor to see which entries and why.
                </span>
              )}
              {setup.root === "rejected" && (
                <span className="setup-note">
                  ~/.claude is a link or not a folder. Seiri does not read it.
                </span>
              )}
            </div>
            <span className={`setup-pill ${pill.tone}`}>{pill.label}</span>
          </li>
          <li className="setup-row setup-option">
            <input
              id="setup-mcp"
              type="checkbox"
              checked={mcp}
              disabled={!found || busy}
              onChange={(event) => setMcp(event.target.checked)}
            />
            <div className="setup-text">
              <label htmlFor="setup-mcp">
                MCP servers from ~/.claude.json
              </label>
              <span className="setup-counts">
                Server payloads go to the OS keyring, not to a file.
              </span>
            </div>
          </li>
        </ul>

        <h2 className="first-run-heading">Import plan</h2>
        <div className="import-plan">
          <strong>One profile: {standardProfile}</strong>
          <p>
            {standardProfile} contains all imported items. You can edit it or
            add more profiles later.
          </p>
        </div>
        <p className="profile-notice">
          Nothing in ~/.claude changes now. Seiri makes a backup before the
          first activation.
        </p>

        <p role="status" aria-label="Import status" className="profile-status">
          {state.status === "running" ? stepText[state.step] : ""}
        </p>
        {state.status === "failed" && (
          <div className="profile-error" role="alert">
            <CircleX aria-hidden="true" />
            <div>
              <p>{state.message}</p>
              <Button variant="outline" size="sm" onClick={start}>
                Retry
              </Button>
            </div>
          </div>
        )}

        <div className="first-run-footer">
          <span>{found && (files || mcp) ? "1 of 1" : "0 of 1"} found setups selected</span>
          <div className="profile-actions">
            <Button variant="outline" disabled={busy} onClick={onSkip}>
              Start without import
            </Button>
            <Button
              disabled={busy || (!files && !mcp)}
              onClick={start}
            >
              Import and continue
            </Button>
          </div>
        </div>
      </main>
    </>
  );
}
