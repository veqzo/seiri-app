import {
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type ComponentType,
  type KeyboardEvent,
} from "react";
import {
  Activity,
  Bot,
  CornerDownLeft,
  FileText,
  Layers3,
  Plug,
  Plus,
  RefreshCw,
  Search,
} from "lucide-react";
import {
  buildEntries,
  isMac,
  filterGroups,
  splitMatch,
  type PaletteEntry,
  type PaletteGroupId,
  type PaletteSource,
  type PaletteTarget,
} from "@/lib/command-palette";

type Icon = ComponentType<{ "aria-hidden": "true" }>;
const groupIcons: Record<PaletteGroupId, Icon> = {
  actions: Activity,
  profiles: Layers3,
  skills: FileText,
  agents: Bot,
  mcp: Plug,
};
const actionIcons: Record<string, Icon> = {
  doctor: Activity,
  "new-profile": Plus,
  "rescan-library": RefreshCw,
};
const mono = new Set<PaletteGroupId>(["skills", "agents", "mcp"]);

function Label({ entry, query }: { entry: PaletteEntry; query: string }) {
  return (
    <span
      className={`palette-label${mono.has(entry.group) ? " mono" : ""}`}
      title={entry.label}
    >
      {splitMatch(entry.label, query).map((segment, index) =>
        segment.match ? <mark key={index}>{segment.text}</mark> : segment.text,
      )}
    </span>
  );
}

/**
 * Keyboard access to profiles, library items and actions (DESIGN.md 6.10). It only navigates:
 * choosing an entry hands a target to the caller and never writes anything itself.
 */
export function CommandPalette({
  open,
  source,
  onClose,
  onSelect,
}: {
  open: boolean;
  source: PaletteSource;
  onClose: () => void;
  onSelect: (target: PaletteTarget) => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const id = useId();
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);

  useEffect(() => {
    const element = dialog.current;
    if (open && !element?.open) element?.showModal();
    if (!open && element?.open) element.close();
  }, [open]);

  const entries = useMemo(() => buildEntries(source), [source]);
  const groups = useMemo(() => filterGroups(entries, query), [entries, query]);
  const flat = groups.flatMap((group) => group.entries);
  const current = Math.min(active, Math.max(flat.length - 1, 0));
  const optionId = (entry: PaletteEntry) => `${id}-${entry.id}`;

  function reset() {
    setQuery("");
    setActive(0);
  }
  function close() {
    reset();
    onClose();
  }
  function choose(entry: PaletteEntry | undefined) {
    if (!entry) return;
    reset();
    onSelect(entry.target);
  }
  function onKeyDown(event: KeyboardEvent) {
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      if (flat.length === 0) return;
      const step = event.key === "ArrowDown" ? 1 : flat.length - 1;
      setActive((current + step) % flat.length);
    } else if (event.key === "Enter" && !event.nativeEvent.isComposing) {
      event.preventDefault();
      choose(flat[current]);
    }
  }

  return (
    <dialog
      ref={dialog}
      className="palette"
      aria-label="Command palette"
      onCancel={(event) => {
        event.preventDefault();
        close();
      }}
      onClick={(event) => {
        if (event.target === event.currentTarget) close();
      }}
    >
      {open && (
        <>
          <div className="palette-header">
            <Search aria-hidden="true" />
            <input
              autoFocus
              role="combobox"
              aria-label="Search profiles, library and actions"
              aria-autocomplete="list"
              aria-expanded={flat.length > 0}
              aria-controls={flat.length > 0 ? `${id}-list` : undefined}
              aria-activedescendant={flat[current] ? optionId(flat[current]) : undefined}
              autoComplete="off"
              spellCheck={false}
              placeholder="Search profiles, library and actions"
              value={query}
              onChange={(event) => {
                setQuery(event.target.value);
                setActive(0);
              }}
              onKeyDown={onKeyDown}
            />
            <kbd>Esc</kbd>
          </div>
          {flat.length > 0 ? (
            <div className="palette-list" role="listbox" id={`${id}-list`} aria-label="Results">
              {groups.map((group) => (
                <div key={group.id} role="group" aria-labelledby={`${id}-${group.id}`}>
                  <div className="palette-group" id={`${id}-${group.id}`}>
                    {group.title}
                  </div>
                  {group.entries.map((entry) => {
                    const Icon =
                      entry.target.kind === "action"
                        ? actionIcons[entry.target.action]
                        : groupIcons[entry.group];
                    const selected = flat[current] === entry;
                    return (
                      <div
                        key={entry.id}
                        id={optionId(entry)}
                        role="option"
                        aria-selected={selected}
                        className="palette-option"
                        ref={(node) => {
                          if (selected) node?.scrollIntoView({ block: "nearest" });
                        }}
                        onMouseMove={() => setActive(flat.indexOf(entry))}
                        onClick={() => choose(entry)}
                      >
                        <span className="palette-tile">
                          <Icon aria-hidden="true" />
                        </span>
                        <Label entry={entry} query={query} />
                        {entry.hint && <span className="palette-hint">{entry.hint}</span>}
                        {selected && <CornerDownLeft className="palette-enter" aria-hidden="true" />}
                      </div>
                    );
                  })}
                </div>
              ))}
            </div>
          ) : (
            <div className="palette-empty" role="status">
              <p>
                No matches for “<span>{query.trim()}</span>”
              </p>
              <p>Try part of a name, for example “ktor” or “sync”.</p>
            </div>
          )}
          <div className="palette-footer">
            <span>↑↓ navigate</span>
            <span>↵ open</span>
            <span>Esc close</span>
            <span>{isMac ? "⌘K" : "Ctrl K"}</span>
          </div>
        </>
      )}
    </dialog>
  );
}
