import { invoke, isTauri } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";
import { storageError } from "@/lib/profiles";

/** A registered project (ADR 0027). The path is for display only; IPC sends the ID. */
export interface Project {
  id: string;
  name: string;
  path: string;
  available: boolean;
  activeProfile: string | null;
  stateUnavailable: boolean;
  pending: boolean;
}
interface Listing {
  projects: Project[];
  skipped: number;
  globalProfile: string | null;
  globalPending: boolean;
}
const empty: Listing = { projects: [], skipped: 0, globalProfile: null, globalPending: false };

export function useProjects() {
  const [available] = useState(isTauri);
  const [listing, setListing] = useState<Listing>(empty);
  const [selectedId, select] = useState<string | null>(null);
  const [loading, setLoading] = useState(available);
  const [working, setWorking] = useState(false);
  const [loadError, setLoadError] = useState("");
  const [refresh, setRefresh] = useState(0);

  useEffect(() => {
    if (!available) return;
    let cancelled = false;
    invoke<Listing>("list_projects")
      .then((result) => {
        if (!cancelled) {
          setListing(result);
          setLoadError("");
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
    setRefresh((value) => value + 1);
  }

  /** Runs a project command, then reloads the list. Returns the error text, or "" on success. */
  async function run(command: string, args?: Record<string, unknown>): Promise<string> {
    setWorking(true);
    try {
      const result = await invoke<Project | null | undefined>(command, args);
      if (result && typeof result === "object" && "id" in result) select(result.id);
      reload();
      return "";
    } catch (error) {
      return storageError(error);
    } finally {
      setWorking(false);
    }
  }

  const selected =
    listing.projects.find((project) => project.id === selectedId) ?? listing.projects[0];
  return {
    ...listing,
    selected,
    select,
    available,
    loading,
    working,
    loadError,
    reload,
    add: () => run("register_project"),
    relink: (id: string) => run("relink_project", { project: id }),
    remove: (id: string) => run("unregister_project", { project: id }),
  };
}
export type ProjectsModel = ReturnType<typeof useProjects>;
