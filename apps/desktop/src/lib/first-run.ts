import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";
import type { ImportReport, LibraryItem, McpImportReport } from "@/lib/library";
import { storageError } from "@/lib/profiles";

export interface Setup {
  binary: boolean;
  root: "present" | "missing" | "rejected";
  instructions: number;
  skills: number;
  agents: number;
  commands: number;
  issues: number;
}
export type Detection =
  | { status: "loading" }
  | { status: "ready"; setup: Setup }
  | { status: "failed" };

export const standardProfile = "standard";

/** Runs `detect_setup` once when `enabled` turns true. */
export function useSetupDetection(enabled: boolean): Detection {
  const [detection, setDetection] = useState<Detection>({ status: "loading" });
  useEffect(() => {
    if (!enabled) return;
    let cancelled = false;
    invoke<Setup>("detect_setup")
      .then((setup) => {
        if (!cancelled) setDetection({ status: "ready", setup });
      })
      .catch(() => {
        if (!cancelled) setDetection({ status: "failed" });
      });
    return () => {
      cancelled = true;
    };
  }, [enabled]);
  return detection;
}

export type Step = "files" | "mcp" | "create" | "references";
/** Names the failed step in the error shown to the user. */
export const stepLabel: Record<Step, string> = {
  files: "Importing files",
  mcp: "Importing MCP servers",
  create: "Creating the profile",
  references: "Adding items to the profile",
};
const steps: Step[] = ["files", "mcp", "create", "references"];
export interface Choice {
  files: boolean;
  mcp: boolean;
}

interface References {
  targets: string[];
  mcp: string[];
  skills: string[];
  agents: string[];
  commands: string[];
  instructions: string | null;
}
const empty: References = {
  targets: ["claude"],
  mcp: [],
  skills: [],
  agents: [],
  commands: [],
  instructions: null,
};
/** All library items; only the first instructions item can be selected. */
function references(items: LibraryItem[]): References {
  const names = (kind: LibraryItem["kind"]) =>
    items.filter((item) => item.kind === kind).map((item) => item.name);
  return {
    targets: ["claude"],
    mcp: names("mcp"),
    skills: names("skill"),
    agents: names("agent"),
    commands: names("command"),
    instructions: names("instructions")[0] ?? null,
  };
}

const partial = "Some items could not be imported. Check folder permissions and the OS keyring, then retry.";

async function runStep(step: Step) {
  if (step === "files") {
    const report = await invoke<ImportReport>("import_claude_library");
    if (report.failed > 0) throw partial;
  } else if (step === "mcp") {
    const report = await invoke<McpImportReport>("import_claude_mcp");
    if (report.failed > 0) throw partial;
  } else if (step === "create") {
    // A retry after a lost response finds the profile this flow created.
    const listing = await invoke<{ profiles: { name: string }[] }>("list_profiles");
    if (listing.profiles.some((profile) => profile.name === standardProfile)) return;
    await invoke("create_profile", { name: standardProfile });
  } else {
    // The current references are the expected value, so a retry after a lost
    // response does not fail the optimistic check.
    const expected = await invoke<References>("load_profile_references", {
      name: standardProfile,
    });
    const listing = await invoke<{ items: LibraryItem[] }>("list_library");
    await invoke("save_profile_references", {
      name: standardProfile,
      expected: { ...empty, ...expected, mcp: expected.mcp ?? [] },
      references: { ...references(listing.items), targets: expected.targets },
    });
  }
}

export type ImportState =
  | { status: "idle" }
  | { status: "running"; step: Step }
  | { status: "failed"; step: Step; message: string }
  | { status: "done" };

/**
 * Runs the selected steps in order. After a failure, `start()` resumes at the
 * failed step; earlier results stay in place.
 */
export function useFirstRunImport(choice: Choice, onDone: () => void) {
  const [state, setState] = useState<ImportState>({ status: "idle" });
  const running = useRef(false);
  async function start() {
    if (running.current) return;
    running.current = true;
    try {
      await runSteps();
    } finally {
      running.current = false;
    }
  }
  async function runSteps() {
    const from = state.status === "failed" ? steps.indexOf(state.step) : 0;
    const selected = steps
      .slice(from)
      .filter((step) => (step === "files" ? choice.files : step === "mcp" ? choice.mcp : true));
    for (const step of selected) {
      setState({ status: "running", step });
      try {
        await runStep(step);
      } catch (error) {
        setState({
          status: "failed",
          step,
          message: `${stepLabel[step]} failed. ${storageError(error)}`,
        });
        return;
      }
    }
    setState({ status: "done" });
    onDone();
  }
  return { state, start };
}
