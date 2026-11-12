import { useEffect, useState } from "react";
import {
  Activity,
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
import { Library as LibraryPage } from "@/components/library";
import { useLibrary } from "@/lib/library";
import { Doctor } from "@/components/doctor";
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
  const [page, setPage] = useState<"profiles" | "library" | "doctor">(
    "profiles",
  );
  const [editing, setEditing] = useState(false);

  useEffect(() => {
    applyTheme(theme);
    return watchSystemTheme(() => applyTheme(theme));
  }, [theme]);

  function selectTheme(value: ThemePreference) {
    saveTheme(value);
    setTheme(value);
  }

  return (
    <div className="app-shell">
      <a className="skip-link" href="#main">
        Skip to content
      </a>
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
          />
        ) : page === "library" ? (
          <LibraryPage model={library} />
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
    </div>
  );
}
