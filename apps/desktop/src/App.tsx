import { useEffect, useMemo, useState } from "react";
import {
  Activity,
  FolderTree,
  Layers3,
  Library,
  LockKeyhole,
  Monitor,
  Moon,
  Sun,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Profiles } from "@/components/profiles";
import { useProfiles } from "@/lib/profiles";
import { Projects } from "@/components/projects";
import { useProjects } from "@/lib/projects";
import { Library as LibraryPage } from "@/components/library";
import { itemKey, useLibrary } from "@/lib/library";
import { useTrayNavigation } from "@/lib/tray";
import { CommandPalette } from "@/components/command-palette";
import { isMac, type PaletteAction, type PaletteSource, type PaletteTarget } from "@/lib/command-palette";
import { Doctor } from "@/components/doctor";
import { FirstRun } from "@/components/first-run";
import { standardProfile, useSetupDetection } from "@/lib/first-run";
import {
  applyTheme,
  readTheme,
  saveTheme,
  watchSystemTheme,
  type ThemePreference,
} from "@/lib/theme";

const themes = [
  { value: "system", label: "System", icon: Monitor },
  { value: "light", label: "Light", icon: Sun },
  { value: "dark", label: "Dark", icon: Moon },
] as const;

export function App() {
  const [theme, setTheme] = useState<ThemePreference>(readTheme);
  const profiles = useProfiles();
  const library = useLibrary();
  const projects = useProjects();
  const [page, setPage] = useState<"profiles" | "projects" | "library" | "doctor">(
    "profiles",
  );
  const [editing, setEditing] = useState(false);
  // A tray or palette request remounts Profiles with a preview or the new-profile form open.
  // Both are one-shot: the key remounts the page, the request is cleared once the page has read it.
  const [profilesKey, setProfilesKey] = useState(0);
  const [entry, setEntry] = useState<{ preview?: string; create?: boolean } | null>(null);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [libraryKey, setLibraryKey] = useState(0);
  const [libraryTarget, setLibraryTarget] = useState<string | null>(null);
  // The tray only navigates. A running edit, preview or write is never interrupted.
  useTrayNavigation((target) => {
    if (editing) return;
    if (target.kind === "doctor") {
      setPage("doctor");
    } else {
      profiles.select(target.name);
      setPage("profiles");
      setEditing(true);
      setEntry({ preview: target.name });
      setProfilesKey((value) => value + 1);
    }
  });
  // Decided once per start (docs/p1-first-run.md, "Trigger").
  const [firstRun, setFirstRun] = useState<"pending" | "detect" | "show" | "done">(
    "pending",
  );
  if (firstRun === "pending" && !profiles.loading && !library.loading) {
    const empty =
      profiles.available &&
      !profiles.loadError &&
      !library.error &&
      profiles.profiles.length === 0 &&
      library.items.length === 0;
    setFirstRun(empty ? "detect" : "done");
  }
  const detection = useSetupDetection(firstRun === "detect");
  if (firstRun === "detect" && detection.status !== "loading")
    setFirstRun(detection.status === "ready" ? "show" : "done");

  const canOpenPalette = firstRun === "done" && !editing;
  useEffect(() => {
    function onKeyDown(event: KeyboardEvent) {
      const modifier = isMac ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
      if (!modifier || event.altKey || event.shiftKey || event.key.toLowerCase() !== "k") return;
      event.preventDefault();
      // Never interrupt an edit, a preview or another open dialog.
      if (canOpenPalette && !document.querySelector("dialog[open]")) setPaletteOpen(true);
    }
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [canOpenPalette]);

  const paletteActions = useMemo(() => {
    const actions: PaletteAction[] = ["doctor"];
    if (profiles.available && !profiles.loadError && !profiles.loading) actions.push("new-profile");
    if (library.available) actions.push("rescan-library");
    return actions;
  }, [profiles.available, profiles.loadError, profiles.loading, library.available]);
  const paletteSource = useMemo<PaletteSource>(
    () => ({ actions: paletteActions, profiles: profiles.profiles, library: library.items }),
    [paletteActions, profiles.profiles, library.items],
  );
  function selectPaletteTarget(target: PaletteTarget) {
    setPaletteOpen(false);
    if (target.kind === "profile") {
      profiles.select(target.name);
      setPage("profiles");
    } else if (target.kind === "library") {
      setLibraryTarget(itemKey({ kind: target.itemKind, name: target.name }));
      setLibraryKey((value) => value + 1);
      setPage("library");
    } else if (target.action === "doctor") {
      setPage("doctor");
    } else if (target.action === "rescan-library") {
      library.reload();
      setPage("library");
    } else {
      setPage("profiles");
      setEditing(true);
      setEntry({ create: true });
      setProfilesKey((value) => value + 1);
    }
  }

  useEffect(() => {
    applyTheme(theme);
    return watchSystemTheme(() => applyTheme(theme));
  }, [theme]);

  function selectTheme(value: ThemePreference) {
    saveTheme(value);
    setTheme(value);
  }

  function finishImport() {
    profiles.reload();
    library.reload();
    profiles.select(standardProfile);
    setPage("profiles");
    setFirstRun("done");
  }

  const skipLink = (
    <a className="skip-link" href="#main">
      Skip to content
    </a>
  );
  const header = (
    <header className="app-header">
        <div className="brand">
          <span className="brand-mark" lang="ja" aria-hidden="true">
            整
          </span>
          <span>Seiri</span>
        </div>
        <span className="header-description">
          Your agent setups, in one place
        </span>
        <span className="build-label">Pre-alpha</span>
    </header>
  );

  if (firstRun === "show" && detection.status === "ready")
    return (
      <div className="app-shell first-run-shell">
        {skipLink}
        {header}
        <FirstRun
          setup={detection.setup}
          onImported={finishImport}
          onSkip={() => setFirstRun("done")}
        />
      </div>
    );

  return (
    <div className="app-shell">
      {skipLink}
      {header}

      <aside className="sidebar" aria-label="Sidebar">
        <nav aria-label="Main navigation">
          <button
            className={`nav-item${page === "profiles" ? " current" : ""}`}
            disabled={editing}
            onClick={() => setPage("profiles")}
            aria-current={page === "profiles" ? "page" : undefined}
          >
            <Layers3 aria-hidden="true" />
            <span>Profiles</span>
            <span className="nav-count">{profiles.profiles.length}</span>
          </button>
          <button
            className={`nav-item${page === "projects" ? " current" : ""}`}
            disabled={editing}
            onClick={() => setPage("projects")}
            aria-current={page === "projects" ? "page" : undefined}
          >
            <FolderTree aria-hidden="true" />
            <span>Projects</span>
            <span className="nav-count">{projects.projects.length}</span>
          </button>
          <button
            className={`nav-item${page === "library" ? " current" : ""}`}
            disabled={editing}
            onClick={() => setPage("library")}
            aria-current={page === "library" ? "page" : undefined}
          >
            <Library aria-hidden="true" />
            <span>Library</span>
            <span className="nav-count">{library.items.length}</span>
          </button>
          <button
            className={`nav-item${page === "doctor" ? " current" : ""}`}
            disabled={editing}
            onClick={() => setPage("doctor")}
            aria-current={page === "doctor" ? "page" : undefined}
          >
            <Activity aria-hidden="true" />
            <span>Doctor</span>
          </button>
        </nav>
        <div className="sidebar-profiles">
          <h2>Profiles</h2>
          {profiles.profiles.length === 0 ? (
            <p>
              {profiles.loading
                ? "Loading…"
                : profiles.loadError
                  ? "Profiles unavailable"
                  : "No profiles added"}
            </p>
          ) : (
            profiles.profiles.map((profile) => (
              <button
                key={profile.name}
                className="sidebar-profile"
                title={profile.name}
                aria-pressed={profiles.selected?.name === profile.name}
                disabled={profiles.loading || profiles.saving || editing}
                onClick={() => {
                  profiles.select(profile.name);
                  setPage("profiles");
                }}
              >
                {profile.name}
              </button>
            ))
          )}
        </div>
        <div className="sidebar-footer">
          <LockKeyhole aria-hidden="true" />
          <div>
            <span>Local only</span>
            <p>Sync is not set up</p>
          </div>
        </div>
      </aside>

      <main id="main" tabIndex={-1}>
        <div className="mobile-navigation" role="group" aria-label="Pages">
          <Button
            variant="ghost"
            disabled={editing}
            aria-pressed={page === "profiles"}
            onClick={() => setPage("profiles")}
          >
            Profiles
          </Button>
          <Button
            variant="ghost"
            disabled={editing}
            aria-pressed={page === "projects"}
            onClick={() => setPage("projects")}
          >
            Projects
          </Button>
          <Button
            variant="ghost"
            disabled={editing}
            aria-pressed={page === "library"}
            onClick={() => setPage("library")}
          >
            Library
          </Button>
          <Button
            variant="ghost"
            disabled={editing}
            aria-pressed={page === "doctor"}
            onClick={() => setPage("doctor")}
          >
            Doctor
          </Button>
        </div>
        {page === "profiles" ? (
          <Profiles
            model={profiles}
            library={library}
            onEditingChange={setEditing}
            key={profilesKey}
            initialPreview={entry?.preview}
            initialCreate={entry?.create}
            onInitialConsumed={() => setEntry(null)}
          />
        ) : page === "projects" ? (
          <Projects
            model={projects}
            library={library}
            onEditingChange={setEditing}
          />
        ) : page === "library" ? (
          <LibraryPage
            model={library}
            key={libraryKey}
            initialSelected={libraryTarget ?? undefined}
            onInitialConsumed={() => setLibraryTarget(null)}
          />
        ) : (
          <Doctor />
        )}
        <footer className="page-footer">
          <span>Appearance</span>
          <div className="theme-options" role="group" aria-label="Appearance">
            {themes.map(({ value, label, icon: Icon }) => (
              <Button
                key={value}
                variant="ghost"
                size="sm"
                className="theme-option"
                aria-pressed={theme === value}
                onClick={() => selectTheme(value)}
              >
                <Icon aria-hidden="true" />
                {label}
              </Button>
            ))}
          </div>
        </footer>
      </main>
      <CommandPalette
        open={paletteOpen}
        source={paletteSource}
        onClose={() => setPaletteOpen(false)}
        onSelect={selectPaletteTarget}
      />
    </div>
  );
}
