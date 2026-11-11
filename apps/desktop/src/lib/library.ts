import { invoke, isTauri } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";
import { storageError } from "@/lib/profiles";

export type LibraryKind =
  "mcp" | "skill" | "agent" | "command" | "instructions";
export const libraryKinds: { kind: LibraryKind; label: string }[] = [
  { kind: "mcp", label: "MCP servers" },
  { kind: "skill", label: "Skills" },
  { kind: "agent", label: "Subagents" },
  { kind: "command", label: "Commands" },
  { kind: "instructions", label: "Instructions" },
];
export interface LibraryItem {
  kind: LibraryKind;
  name: string;
  bytes: number;
}
interface Listing {
  items: LibraryItem[];
  rejected: number;
}
export interface ImportReport {
  imported: number;
  conflicts: number;
  rejected: number;
  failed: number;
  sourceMissing: boolean;
}
export interface McpImportReport extends ImportReport {
  cleanupFailed: number;
}
export const itemKey = (item: Pick<LibraryItem, "kind" | "name">) =>
  `${item.kind}:${item.name}`;

export function useLibrary() {
  const [available] = useState(isTauri);
  const [listing, setListing] = useState<Listing>({ items: [], rejected: 0 });
  const [loading, setLoading] = useState(available);
  const [importing, setImporting] = useState(false);
  const [mcpImporting, setMcpImporting] = useState(false);
  const [mcpReport, setMcpReport] = useState<McpImportReport | null>(null);
  const [error, setError] = useState("");
  const [revision, setRevision] = useState(0);
  const [report, setReport] = useState<ImportReport | null>(null);
  useEffect(() => {
    if (!available) return;
    let cancelled = false;
    invoke<Listing>("list_library")
      .then((result) => {
        if (!cancelled) {
          setListing(result);
          setLoading(false);
        }
      })
      .catch((error: unknown) => {
        if (!cancelled) {
          setError(storageError(error));
          setLoading(false);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [available, revision]);
  function reload() {
    setError("");
    setLoading(true);
    setRevision((value) => value + 1);
  }
  async function importClaude() {
    setMcpReport(null);
    setImporting(true);
    setError("");
    setReport(null);
    try {
      const result = await invoke<ImportReport>("import_claude_library");
      setReport(result);
      reload();
    } catch (error) {
      setError(storageError(error));
    } finally {
      setImporting(false);
    }
  }
  async function importMcp() {
    setMcpImporting(true);
    setMcpReport(null);
    setReport(null);
    setError("");
    try {
      const result = await invoke<McpImportReport>("import_claude_mcp");
      setMcpReport(result);
      reload();
    } catch (error) {
      setError(storageError(error));
    } finally {
      setMcpImporting(false);
    }
  }
  return {
    ...listing,
    available,
    loading,
    importing,
    mcpImporting,
    mcpReport,
    importMcp,
    error,
    report,
    reload,
    importClaude,
    revision,
  };
}
export type LibraryModel = ReturnType<typeof useLibrary>;
