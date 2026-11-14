import { invoke, isTauri } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";
import { storageError } from "@/lib/profiles";

export type Severity = "error" | "warning" | "info";
export type Rule =
  | "binary-missing"
  | "config-root"
  | "broken-link"
  | "inventory"
  | "loose-skill-file"
  | "front-matter"
  | "duplicate-name"
  | "large-instructions"
  | "stale-reference";
export interface Finding {
  severity: Severity;
  rule: Rule;
  subject: string;
  locations: string[];
}
export interface DoctorReport {
  findings: Finding[];
  filesRead: number;
  profilesChecked: number;
}

export const severities: { severity: Severity; label: string }[] = [
  { severity: "error", label: "Errors" },
  { severity: "warning", label: "Warnings" },
  { severity: "info", label: "Hints" },
];

/** Title and explanation per rule (meta repo: docs/p1-doctor.md). */
export const ruleText: Record<Rule, { title: string; detail: string }> = {
  "binary-missing": {
    title: "Claude Code is not installed",
    detail:
      "No claude binary was found in PATH. Install Claude Code, then check again.",
  },
  "config-root": {
    title: "Claude Code folder",
    detail:
      "~/.claude is missing, a link, a file or unreadable. A missing folder means that Claude Code is not set up yet.",
  },
  "broken-link": {
    title: "Broken link",
    detail: "This entry is a link or junction whose target does not exist.",
  },
  inventory: {
    title: "Entry not checked",
    detail:
      "Doctor did not read this entry: an unexpected file type (such as a socket), a skill folder without SKILL.md, a file that is too large, a protected name, a link to a network target or a read error.",
  },
  "loose-skill-file": {
    title: "Loose file in skills/",
    detail:
      "Skills are folders with a SKILL.md. This file is not a skill, so Seiri ignores it. Nothing is wrong; move it into a skill folder if it belongs to one.",
  },
  "front-matter": {
    title: "Front matter missing or not closed",
    detail:
      "Skills and subagents start with a front matter block between two --- lines.",
  },
  "duplicate-name": {
    title: "Duplicate name",
    detail:
      "Two or more files use this name. Claude Code can load only one of them.",
  },
  "large-instructions": {
    title: "Large CLAUDE.md",
    detail:
      "CLAUDE.md is above 2,000 estimated tokens. It is loaded into every session.",
  },
  "stale-reference": {
    title: "Profile references a missing item",
    detail:
      "This profile selects library items that are missing or invalid. Edit the profile or import the items.",
  },
};

export const findingKey = (finding: Finding) =>
  `${finding.rule}:${finding.subject}:${finding.locations.join("|")}`;

type State =
  | { status: "idle" }
  | { status: "loading" }
  | { status: "ready"; report: DoctorReport; checkedAt: Date }
  | { status: "error"; message: string };

export function useDoctor() {
  const [available] = useState(isTauri);
  const [state, setState] = useState<State>(
    available ? { status: "loading" } : { status: "idle" },
  );
  const [revision, setRevision] = useState(0);
  useEffect(() => {
    if (!available) return;
    let cancelled = false;
    invoke<DoctorReport>("run_doctor")
      .then((report) => {
        if (!cancelled)
          setState({ status: "ready", report, checkedAt: new Date() });
      })
      .catch((error: unknown) => {
        if (!cancelled)
          setState({ status: "error", message: storageError(error) });
      });
    return () => {
      cancelled = true;
    };
  }, [available, revision]);
  function check() {
    setState({ status: "loading" });
    setRevision((value) => value + 1);
  }
  return { available, state, check };
}
export type DoctorModel = ReturnType<typeof useDoctor>;
