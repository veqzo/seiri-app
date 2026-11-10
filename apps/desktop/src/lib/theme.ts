export type ThemePreference = "system" | "light" | "dark";
export const themeKey = "seiri.theme";
const systemTheme = window.matchMedia("(prefers-color-scheme: dark)");

export function readTheme(): ThemePreference {
  try {
    const saved = localStorage.getItem(themeKey);
    if (saved === "light" || saved === "dark") return saved;
  } catch {
    // Theme selection still works when browser storage is unavailable.
  }
  return "system";
}

export function applyTheme(preference: ThemePreference) {
  const dark =
    preference === "dark" || (preference === "system" && systemTheme.matches);
  document.documentElement.dataset.theme = dark ? "dark" : "light";
  document.documentElement.classList.toggle("dark", dark);
}

export function saveTheme(preference: ThemePreference) {
  try {
    localStorage.setItem(themeKey, preference);
  } catch {
    // Only persistence is unavailable. Apply the preference for this window.
  }
  applyTheme(preference);
}

export function watchSystemTheme(onChange: () => void) {
  systemTheme.addEventListener("change", onChange);
  return () => systemTheme.removeEventListener("change", onChange);
}
