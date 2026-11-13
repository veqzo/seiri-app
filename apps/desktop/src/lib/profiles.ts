import { invoke, isTauri } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";

export interface ProfileSummary {
  name: string;
  scope: "global" | "project";
  targets: string[];
  skills: number;
  agents: number;
  commands: number;
  mcp: number;
  instructions: number;
}
interface Listing {
  profiles: ProfileSummary[];
  skipped: number;
}
export type ProfileAction = "create" | "rename" | "duplicate";

/** `project` is a registered project ID; without it the hook uses the global profiles. */
export function useProfiles(project?: string) {
  const [available] = useState(isTauri);
  const [listing, setListing] = useState<Listing>({ profiles: [], skipped: 0 });
  const [selectedName, select] = useState<string | null>(null);
  const [loading, setLoading] = useState(available);
  const [saving, setSaving] = useState(false);
  const [loadError, setLoadError] = useState("");
  const [refresh, setRefresh] = useState(0);

  useEffect(() => {
    if (!available) return;
    let cancelled = false;
    invoke<Listing>("list_profiles", { project })
      .then((result) => {
        if (!cancelled) {
          setListing(result);
          setLoading(false);
        }
      })
      .catch((error: unknown) => {
        if (!cancelled) {
          setLoadError(storageError(error));
          setLoading(false);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [available, refresh, project]);

  function reload() {
    setLoading(true);
    setLoadError("");
    setRefresh((value) => value + 1);
  }

  async function save(action: ProfileAction, name: string, source?: string) {
    setSaving(true);
    try {
      const profile = await invoke<ProfileSummary>(
        `${action}_profile`,
        action === "create" ? { name, project } : { name: source, newName: name, project },
      );
      setListing((current) => ({
        ...current,
        profiles: [
          ...current.profiles.filter(
            (item) =>
              item.name !== profile.name &&
              (action !== "rename" || item.name !== source),
          ),
          profile,
        ].sort((a, b) => a.name.localeCompare(b.name)),
      }));
      select(profile.name);
      return profile;
    } finally {
      setSaving(false);
    }
  }

  function update(profile: ProfileSummary) {
    setListing((current) => ({
      ...current,
      profiles: current.profiles.map((item) =>
        item.name === profile.name ? profile : item,
      ),
    }));
  }

  const selected =
    listing.profiles.find((profile) => profile.name === selectedName) ??
    listing.profiles[0];
  return {
    ...listing,
    selected,
    select,
    available,
    loading,
    saving,
    loadError,
    reload,
    save,
    update,
  };
}

export interface TokenEstimate {
  startup: number;
  onCall: number;
  mcpServers: number;
  missing: number;
}
export type EstimateState =
  | { status: "loading" }
  | { status: "ready"; estimate: TokenEstimate }
  | { status: "failed" };

export function useTokenEstimate(profile: ProfileSummary | null, project?: string): EstimateState {
  const key = profile
    ? [profile.name, profile.skills, profile.agents, profile.commands, profile.mcp, profile.instructions].join("|")
    : "";
  return useEstimate(profile?.name ?? null, key, project);
}

/** Estimate of a profile known only by name, for example the active global profile. */
export function useEstimate(name: string | null, key: string, project?: string): EstimateState {
  const [state, setState] = useState<{ key: string; value: EstimateState } | null>(null);
  const fullKey = `${project ?? ""}|${name ?? ""}|${key}`;
  useEffect(() => {
    if (!name) return;
    let cancelled = false;
    invoke<TokenEstimate>("estimate_profile_tokens", { name, project })
      .then((estimate) => {
        if (!cancelled) setState({ key: fullKey, value: { status: "ready", estimate } });
      })
      .catch(() => {
        if (!cancelled) setState({ key: fullKey, value: { status: "failed" } });
      });
    return () => {
      cancelled = true;
    };
  }, [name, fullKey, project]);
  return state?.key === fullKey ? state.value : { status: "loading" };
}

/** Approximate count, always shown with the "≈" prefix. */
export function formatTokens(count: number): string {
  return `≈ ${count.toLocaleString("en-US")} tokens`;
}

// Native errors use fixed messages. Do not render parser snippets or arbitrary JS errors.
export function storageError(error: unknown): string {
  return typeof error === "string"
    ? error
    : "Profile storage is unavailable. Retry the operation.";
}
export type ProfilesModel = ReturnType<typeof useProfiles>;
