import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { CircleX, Library as LibraryIcon } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  itemKey,
  libraryKinds,
  type LibraryKind,
  type LibraryModel,
} from "@/lib/library";
import { storageError } from "@/lib/profiles";

export function Library({
  model,
  initialSelected,
  onInitialConsumed,
}: {
  model: LibraryModel;
  /** Item key (`kind:name`) selected at mount, for the command palette. */
  initialSelected?: string;
  /** Called once after mount, so the caller can drop a one-shot initial request. */
  onInitialConsumed?: () => void;
}) {
  useEffect(() => onInitialConsumed?.(), []); // eslint-disable-line react-hooks/exhaustive-deps -- once per mount
  const [query, setQuery] = useState("");
  const [kind, setKind] = useState<LibraryKind | "all">("all");
  const [selected, setSelected] = useState(initialSelected ?? "");
  const [preview, setPreview] = useState<{
    key: string;
    text?: string;
    error?: string;
  } | null>(null);
  const items = model.items.filter(
    (item) =>
      (kind === "all" || item.kind === kind) &&
      item.name.toLowerCase().includes(query.toLowerCase()),
  );
  const current = items.find((item) => itemKey(item) === selected) ?? items[0];
  const currentKind = current?.kind;
  const currentName = current?.name;
  const previewKey = `${currentKind}:${currentName}:${model.revision}`;
  useEffect(() => {
    if (!currentKind || !currentName) return;
    let cancelled = false;
    const key = previewKey;
    invoke<string>("preview_library_item", {
      kind: currentKind,
      name: currentName,
    })
      .then((text) => {
        if (!cancelled) setPreview({ key, text });
      })
      .catch((error: unknown) => {
        if (!cancelled) setPreview({ key, error: storageError(error) });
      });
    return () => {
      cancelled = true;
    };
  }, [currentKind, currentName, previewKey, model.items]);
  const busy = model.loading || model.importing || model.mcpImporting;
  const report = model.report;
  const mcpReport = model.mcpReport;
  let status = "";
  if (busy)
    status = model.mcpImporting
      ? "Importing MCP servers into the OS keyring…"
      : model.importing
        ? "Reading and importing local files…"
        : "Loading library…";
  else if (mcpReport)
    status = mcpReport.sourceMissing
      ? "No Claude Code MCP configuration was found at ~/.claude.json."
      : `MCP import: ${mcpReport.imported} added, ${mcpReport.conflicts} already present, ${mcpReport.rejected} rejected, ${mcpReport.failed} failed.`;
  else if (report)
    status = report.sourceMissing
      ? "No Claude Code folder was found at ~/.claude."
      : `Import complete: ${report.imported} added, ${report.conflicts} already present, ${report.rejected} rejected, ${report.failed} failed.`;
  return (
    <>
      <div className="page-heading">
        <div>
          <h1>Library</h1>
          <p>Local building blocks for your profiles.</p>
        </div>
        <div className="profile-actions">
          <Button
            variant="outline"
            disabled={!model.available || busy}
            onClick={model.reload}
          >
            Reload library
          </Button>
          <Button
            variant="outline"
            disabled={!model.available || busy}
            onClick={model.importMcp}
          >
            Import MCP servers
          </Button>
          <Button
            disabled={!model.available || busy}
            onClick={model.importClaude}
          >
            {model.importing ? "Importing…" : "Import from Claude Code"}
          </Button>
        </div>
      </div>
      <p className="profile-notice">
        Import files from ~/.claude or MCP servers from ~/.claude.json. MCP
        payloads stay in the OS keyring. Existing library items are kept.
      </p>
      <p role="status" aria-label="Library status" className="profile-status">
        {status}
      </p>
      {mcpReport && (mcpReport.failed > 0 || mcpReport.cleanupFailed > 0) && (
        <div className="profile-error" role="alert">
          <CircleX aria-hidden="true" />
          <div>
            <p>
              Some MCP servers could not be imported. Check the OS keyring and
              folder permissions, then retry the import.
            </p>
            {mcpReport.cleanupFailed > 0 && (
              <p>
                {mcpReport.cleanupFailed} unused Seiri keyring entries could not
                be removed.
              </p>
            )}
          </div>
        </div>
      )}
      {model.error && (
        <div className="profile-error" role="alert">
          <CircleX aria-hidden="true" />
          <div>
            <p>{model.error}</p>
            <Button variant="outline" onClick={model.reload} disabled={busy}>
              Retry
            </Button>
          </div>
        </div>
      )}
      {model.rejected > 0 && (
        <p className="profile-notice" role="status">
          {model.rejected} library entries could not be read. Check invalid
          files and links, then reload.
        </p>
      )}
      {!model.available && (
        <p className="profile-notice">
          Open the desktop app to read and import your local library.
        </p>
      )}
      <div className="library-search">
        <label htmlFor="library-search">Search library</label>
        <input
          id="library-search"
          type="search"
          value={query}
          onChange={(event) => setQuery(event.target.value)}
          placeholder="Search by name"
        />
      </div>
      <div className="library-filters" role="group" aria-label="Library type">
        <Button
          variant="ghost"
          aria-pressed={kind === "all"}
          onClick={() => setKind("all")}
        >
          All
        </Button>
        {libraryKinds.map(({ kind: value, label }) => (
          <Button
            key={value}
            variant="ghost"
            aria-pressed={kind === value}
            onClick={() => setKind(value)}
          >
            {label}
          </Button>
        ))}
      </div>
      <section
        className="profile-region library-region"
        aria-label="Library"
        tabIndex={0}
        aria-busy={busy}
      >
        {model.loading ? (
          <div className="empty-state">
            <p>Loading local library…</p>
          </div>
        ) : model.error ? (
          <div className="empty-state">
            <h2>Library unavailable</h2>
            <p>Retry loading the library before selecting items.</p>
          </div>
        ) : items.length === 0 ? (
          <div className="empty-state">
            <LibraryIcon className="empty-icon" aria-hidden="true" />
            <h2>
              {model.items.length
                ? "No matching items"
                : "Your library is empty"}
            </h2>
            <p>
              {model.items.length
                ? "Try another name or clear the filters."
                : "Import your Claude Code files to start building a profile."}
            </p>
            {model.items.length > 0 ? (
              <Button
                variant="outline"
                onClick={() => {
                  setQuery("");
                  setKind("all");
                }}
              >
                Clear filters
              </Button>
            ) : (
              <Button
                disabled={!model.available || busy}
                onClick={model.importClaude}
              >
                Import files
              </Button>
            )}
          </div>
        ) : (
          <div className="library-columns">
            <div
              className="library-list"
              role="region"
              aria-label="Library items"
              tabIndex={0}
            >
              {items.map((item) => (
                <button
                  key={itemKey(item)}
                  className="library-row"
                  aria-pressed={current && itemKey(current) === itemKey(item)}
                  onClick={() => setSelected(itemKey(item))}
                >
                  <span className="library-name" title={item.name}>
                    {item.name}
                  </span>
                  <span>
                    {
                      libraryKinds.find((entry) => entry.kind === item.kind)
                        ?.label
                    }
                  </span>
                  <span className="library-size">
                    {item.bytes.toLocaleString("en-US")} B
                  </span>
                </button>
              ))}
            </div>
            {current && (
              <aside className="library-preview" aria-label="Item preview">
                <h2 title={current.name}>{current.name}</h2>
                <p className="profile-notice">
                  {current.kind === "mcp"
                    ? "Protected MCP summary"
                    : `${current.kind === "skill" ? "SKILL.md" : `${current.name}.md`} · Plain-text source`}
                </p>
                <div role="status">
                  {!preview || preview.key !== previewKey
                    ? "Loading preview…"
                    : ""}
                </div>
                {preview?.key === previewKey && preview.error ? (
                  <p className="profile-error" role="alert">
                    {preview.error}
                  </p>
                ) : (
                  <pre tabIndex={0} aria-label="Source preview">
                    {preview?.key === previewKey ? preview.text : ""}
                  </pre>
                )}
              </aside>
            )}
          </div>
        )}
      </section>
    </>
  );
}
