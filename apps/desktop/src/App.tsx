import { useEffect, useState } from "react";
import {
  Activity,
  Layers3,
  Library,
  LockKeyhole,
  Monitor,
  Moon,
  ShieldCheck,
  Sun,
} from "lucide-react";
import { Button } from "@/components/ui/button";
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
          <a className="nav-item current" href="#main" aria-current="page">
            <Layers3 aria-hidden="true" />
            <span>Profiles</span>
            <span className="nav-count">0</span>
          </a>
          <button
            className="nav-item"
            disabled
            title="Library is not available in this build"
          >
            <Library aria-hidden="true" />
            <span>Library</span>
            <span className="coming-soon">Soon</span>
          </button>
          <button
            className="nav-item"
            disabled
            title="Doctor is not available in this build"
          >
            <Activity aria-hidden="true" />
            <span>Doctor</span>
            <span className="coming-soon">Soon</span>
          </button>
        </nav>
        <div className="sidebar-profiles">
          <h2>Profiles</h2>
          <p>No profiles added</p>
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
        <div className="page-heading">
          <div>
            <h1>Profiles</h1>
            <p>Skills, MCP servers and instructions, organized by task.</p>
          </div>
          <span className="count-label">0 profiles</span>
        </div>
        <section
          className="profile-region"
          aria-labelledby="empty-title"
          tabIndex={0}
        >
          <div className="empty-state">
            <Layers3 className="empty-icon" aria-hidden="true" />
            <h2 id="empty-title">No profiles yet</h2>
            <p>Keep a separate agent setup for each kind of work.</p>
            <p className="availability-note">
              Profile import and creation will be available in a future build.
            </p>
          </div>
          <div className="privacy-note">
            <ShieldCheck aria-hidden="true" />
            <p>Your agent configuration has not been read or changed.</p>
          </div>
        </section>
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
