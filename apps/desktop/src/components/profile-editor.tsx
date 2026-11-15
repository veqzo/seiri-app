import { useEffect, useState, type FormEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Button } from "@/components/ui/button";
import {
  itemKey,
  libraryKinds,
  type LibraryItem,
  type LibraryKind,
  type LibraryModel,
} from "@/lib/library";
import { storageError, type ProfileSummary } from "@/lib/profiles";

interface References {
  targets: string[];
  mcp: string[];
  skills: string[];
  agents: string[];
  commands: string[];
  instructions: string | null;
}
const referenceFields = {
  mcp: "mcp",
  skill: "skills",
  agent: "agents",
  command: "commands",
} as const;
function selected(references: References, kind: LibraryKind): string[] {
  return kind === "instructions"
    ? references.instructions
      ? [references.instructions]
      : []
    : references[referenceFields[kind]];
}

export function ProfileEditor({
  name,
  project,
  library,
  onClose,
  onSaved,
}: {
  name: string;
  project?: string;
  library: LibraryModel;
  onClose: () => void;
  onSaved: (summary: ProfileSummary) => void;
}) {
  const [original, setOriginal] = useState<References | null>(null);
  const [draft, setDraft] = useState<References | null>(null);
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  const [retry, setRetry] = useState(0);
  const [query, setQuery] = useState("");
  useEffect(() => {
    let cancelled = false;
    invoke<References>("load_profile_references", { name, project })
      .then((references) => {
        if (!cancelled) {
          const current = { ...references, mcp: references.mcp ?? [] };
          setOriginal(current);
          setDraft(current);
        }
      })
      .catch((error: unknown) => {
        if (!cancelled) setError(storageError(error));
      });
    return () => {
      cancelled = true;
    };
  }, [name, project, retry]);
  const changed =
    !!original && !!draft && JSON.stringify(original) !== JSON.stringify(draft);
  function toggle(kind: LibraryKind, value: string) {
    setDraft((current) => {
      if (!current) return current;
      if (kind === "instructions")
        return {
          ...current,
          instructions: current.instructions === value ? null : value,
        };
      const field = referenceFields[kind];
      return {
        ...current,
        [field]: current[field].includes(value)
          ? current[field].filter((item) => item !== value)
          : [...current[field], value],
      };
    });
  }
  async function save(event: FormEvent) {
    event.preventDefault();
    if (
      !draft ||
      !original ||
      saving ||
      library.loading ||
      library.error ||
      !changed
    )
      return;
    setSaving(true);
    setError("");
    try {
      const summary = await invoke<ProfileSummary>("save_profile_references", {
        name,
        project,
        expected: original,
        references: draft,
      });
      onSaved(summary);
    } catch (error) {
      setError(storageError(error));
    } finally {
      setSaving(false);
    }
  }
  const total = draft
    ? draft.mcp.length +
      draft.skills.length +
      draft.agents.length +
      draft.commands.length +
      (draft.instructions ? 1 : 0)
    : 0;
  return (
    <form
      className="profile-editor"
      onSubmit={save}
      aria-labelledby="editor-title"
      onKeyDown={(event) => {
        if ((event.ctrlKey || event.metaKey) && event.key === "s") {
          event.preventDefault();
          event.currentTarget.requestSubmit();
        }
      }}
    >
      <div className="editor-heading">
        <div>
          <h2 id="editor-title">Edit profile</h2>
          <p className="profile-source" title={name}>
            {name}
          </p>
        </div>
        <span
          className={changed ? "unsaved-status" : "profile-notice"}
          role="status"
        >
          {saving
            ? "Saving…"
            : !draft
              ? "Loading profile…"
              : changed
                ? "Unsaved changes"
                : "All changes saved"}
        </span>
      </div>
      {error && (
        <div className="profile-error" role="alert">
          <p>{error}</p>
          {!draft && (
            <Button
              type="button"
              variant="outline"
              onClick={() => {
                setError("");
                setRetry((value) => value + 1);
              }}
            >
              Retry loading profile
            </Button>
          )}
        </div>
      )}
      {library.error && (
        <div className="profile-error" role="alert">
          <p>{library.error}</p>
          <Button type="button" variant="outline" onClick={library.reload}>
            Retry library
          </Button>
        </div>
      )}
      {draft && (
        <fieldset disabled={saving || !!project}>
          <legend>Target agents</legend>
          {[["claude", "Claude Code"], ["codex", "Codex"], ["antigravity", "Antigravity"]].map(([id, label]) => (
            <label key={id}>
              <input type="checkbox" checked={draft.targets.includes(id)} onChange={() => setDraft((current) => {
                if (!current) return current;
                const targets = current.targets.includes(id) ? current.targets.filter((target) => target !== id) : [...current.targets, id];
                return targets.length ? { ...current, targets } : current;
              })} /> {label}
            </label>
          ))}
          {project && <p>Project profiles target Claude Code.</p>}
        </fieldset>
      )}
      <div className="editor-layout">
        <div
          className="editor-items"
          role="region"
          aria-label="Profile items"
          tabIndex={0}
        >
          <div className="library-search">
            <label htmlFor="editor-search">Search profile items</label>
            <input
              autoFocus
              id="editor-search"
              type="search"
              placeholder="Search by name"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              disabled={saving}
            />
          </div>
          {library.loading ? (
            <p role="status">Loading library…</p>
          ) : (
            draft &&
            libraryKinds.map(({ kind, label }) => {
              const current = selected(draft, kind);
              const originalNames = original ? selected(original, kind) : [];
              const available = library.items.filter(
                (item) => item.kind === kind,
              );
              const missing = [
                ...new Set([...current, ...originalNames]),
              ].filter(
                (value) => !available.some((item) => item.name === value),
              );
              const items: (LibraryItem & { missing?: boolean })[] = [
                ...available,
                ...missing.map((value) => ({
                  kind,
                  name: value,
                  bytes: 0,
                  missing: true,
                })),
              ];
              const visible = items.filter((item) =>
                item.name.toLowerCase().includes(query.toLowerCase()),
              );
              return (
                <fieldset key={kind} disabled={saving}>
                  <legend>
                    {label} <span>{current.length} selected</span>
                  </legend>
                  {kind === "instructions" && (
                    <p className="field-help">
                      Choose one variant, or leave all variants unchecked.
                    </p>
                  )}
                  {visible.length === 0 ? (
                    <p className="profile-notice">
                      {query
                        ? "No matching items."
                        : "No items in the library."}
                    </p>
                  ) : (
                    visible.map((item) => (
                      <label className="editor-item" key={itemKey(item)}>
                        <input
                          type="checkbox"
                          checked={current.includes(item.name)}
                          onChange={() => toggle(kind, item.name)}
                        />
                        <span className="library-name" title={item.name}>
                          {item.name}
                        </span>
                        {item.missing && (
                          <span className="missing-reference">
                            Missing from library
                          </span>
                        )}
                      </label>
                    ))
                  )}
                </fieldset>
              );
            })
          )}
        </div>
        <aside className="editor-summary" aria-label="Selection summary">
          <h3>Selection</h3>
          <p aria-live="polite">{total} items selected</p>
          <p className="profile-notice">The token estimate (≈) for the saved profile appears in the profile view.</p>
          <p className="profile-notice">
            Settings stay unchanged. A backup is created before saving.
          </p>
          {library.items.length === 0 && !library.loading && (
            <p className="profile-notice">
              Import files from the Library page to add building blocks.
            </p>
          )}
        </aside>
      </div>
      <div className="profile-actions editor-actions">
        <Button
          type="button"
          variant="outline"
          disabled={saving}
          onClick={onClose}
        >
          Cancel
        </Button>
        <Button
          type="button"
          variant="outline"
          disabled={!changed || saving}
          onClick={() => {
            setDraft(original);
            setError("");
          }}
        >
          Reset changes
        </Button>
        <Button
          type="submit"
          disabled={!changed || saving || library.loading || !!library.error}
        >
          {saving ? "Saving…" : "Save changes"}
        </Button>
      </div>
    </form>
  );
}
