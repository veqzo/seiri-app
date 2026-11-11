import { invoke, isTauri } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";

export interface ProfileSummary {
  name: string;
  scope: "global";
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

export function useProfiles() {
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
    invoke<Listing>("list_profiles")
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
  }, [available, refresh]);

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
        action === "create" ? { name } : { name: source, newName: name },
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

// Native errors use fixed messages. Do not render parser snippets or arbitrary JS errors.
export function storageError(error: unknown): string {
  return typeof error === "string"
    ? error
    : "Profile storage is unavailable. Retry the operation.";
}
export type ProfilesModel = ReturnType<typeof useProfiles>;
