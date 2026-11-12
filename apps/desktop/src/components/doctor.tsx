import { useState } from "react";
import { CircleCheck, CircleX, Info, TriangleAlert } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  findingKey,
  ruleText,
  severities,
  useDoctor,
  type Finding,
  type Severity,
} from "@/lib/doctor";

const icons = { error: CircleX, warning: TriangleAlert, info: Info };
const pill: Record<Severity, string> = {
  error: "Error",
  warning: "Warning",
  info: "Hint",
};

function SeverityIcon({ severity }: { severity: Severity }) {
  const Icon = icons[severity];
  return (
    <span className={`doctor-icon ${severity}`} aria-hidden="true">
      <Icon />
    </span>
  );
}

function subline(finding: Finding) {
  if (finding.rule === "stale-reference")
    return `${finding.locations.length - 1} missing · ${finding.locations[0]}`;
  if (finding.locations.length > 1)
    return `${finding.locations.length} locations`;
  return finding.locations[0] ?? finding.subject;
}

export function Doctor() {
  const model = useDoctor();
  const [filter, setFilter] = useState<Severity | null>(null);
  const [selected, setSelected] = useState("");
  const { state } = model;
  const findings = state.status === "ready" ? state.report.findings : [];
  // The index keeps keys unique even if two findings are equal.
  const visible = findings
    .map((finding, index) => ({
      finding,
      key: `${index}:${findingKey(finding)}`,
    }))
    .filter(({ finding }) => !filter || finding.severity === filter);
  const current = visible.find(({ key }) => key === selected) ?? visible[0];
  const detail = current?.finding;
  const busy = state.status === "loading";
  return (
    <>
      <div className="page-heading">
        <div>
          <h1>Doctor</h1>
          <p role="status" aria-label="Doctor status">
            {state.status === "ready"
              ? `Checked at ${state.checkedAt.toLocaleTimeString("en-US", { hour: "2-digit", minute: "2-digit" })} · ${state.report.filesRead} files read, ${state.report.profilesChecked} profiles`
              : busy
                ? "Checking your Claude Code setup…"
                : "Read-only checks of your Claude Code setup."}
          </p>
        </div>
        <div className="profile-actions">
          <Button
            variant="outline"
            disabled={!model.available || busy}
            onClick={model.check}
          >
            {busy ? "Checking…" : "Check again"}
          </Button>
        </div>
      </div>
      <p className="profile-notice">
        Doctor reads ~/.claude and your saved profiles. It changes no file and
        never opens credential files.
      </p>
      {!model.available && (
        <p className="profile-notice">
          Open the desktop app to check your local setup.
        </p>
      )}
      {state.status === "error" && (
        <div className="profile-error" role="alert">
          <CircleX aria-hidden="true" />
          <div>
            <p>{state.message}</p>
            <Button variant="outline" onClick={model.check}>
              Retry
            </Button>
          </div>
        </div>
      )}
      <div
        className="doctor-tiles"
        role="group"
        aria-label="Filter by severity"
      >
        {severities.map(({ severity, label }) => (
          <button
            key={severity}
            className="doctor-tile"
            aria-pressed={filter === severity}
            disabled={state.status !== "ready"}
            onClick={() => setFilter(filter === severity ? null : severity)}
          >
            <SeverityIcon severity={severity} />
            <span className="doctor-count">
              {state.status === "ready"
                ? findings.filter((finding) => finding.severity === severity)
                    .length
                : "–"}
            </span>
            <span>{label}</span>
          </button>
        ))}
      </div>
      <section
        className="profile-region library-region"
        aria-label="Findings"
        aria-busy={busy}
      >
        {busy ? (
          <div className="empty-state">
            <p>Checking your setup…</p>
          </div>
        ) : state.status === "error" ? (
          <div className="empty-state">
            <h2>Check failed</h2>
            <p>Fix the problem above, then retry the check.</p>
          </div>
        ) : state.status !== "ready" ? (
          <div className="empty-state">
            <h2>No check result</h2>
            <p>Run a check in the desktop app to see findings.</p>
          </div>
        ) : visible.length === 0 ? (
          <div className="empty-state">
            <CircleCheck className="empty-icon" aria-hidden="true" />
            <h2>{findings.length ? "No matching findings" : "All good"}</h2>
            <p>
              {findings.length
                ? "Clear the severity filter to see all findings."
                : "No open problems are left."}
            </p>
            {findings.length > 0 && (
              <Button variant="outline" onClick={() => setFilter(null)}>
                Clear filter
              </Button>
            )}
          </div>
        ) : (
          <div className="library-columns doctor-columns">
            <div
              className="library-list"
              role="region"
              aria-label="Finding list"
              tabIndex={0}
            >
              {visible.map(({ finding, key }) => (
                <button
                  key={key}
                  className="doctor-row"
                  aria-pressed={current?.key === key}
                  onClick={() => setSelected(key)}
                >
                  <SeverityIcon severity={finding.severity} />
                  <span className="doctor-row-text">
                    <span className="doctor-title">
                      {ruleText[finding.rule].title}
                    </span>
                    <span className="doctor-sub" title={subline(finding)}>
                      {subline(finding)}
                    </span>
                  </span>
                  <span className={`doctor-pill ${finding.severity}`}>
                    {pill[finding.severity]}
                  </span>
                </button>
              ))}
            </div>
            {detail && (
              <aside className="library-preview" aria-label="Finding detail">
                <span className={`doctor-pill ${detail.severity}`}>
                  {pill[detail.severity]} · {detail.rule}
                </span>
                <h2 className="doctor-detail-title">
                  {ruleText[detail.rule].title}
                </h2>
                <p className="doctor-explanation">
                  {ruleText[detail.rule].detail}
                </p>
                <h3 className="doctor-label">
                  {detail.rule === "stale-reference" ? "Profile" : "Subject"}
                </h3>
                <p className="doctor-mono" title={detail.subject}>
                  {detail.subject}
                </p>
                {detail.locations.length > 0 && (
                  <>
                    <h3 className="doctor-label">Location</h3>
                    <ul className="doctor-locations">
                      {detail.locations.map((location) => (
                        <li
                          key={location}
                          className="doctor-mono"
                          title={location}
                        >
                          {location}
                        </li>
                      ))}
                    </ul>
                  </>
                )}
              </aside>
            )}
          </div>
        )}
      </section>
    </>
  );
}
