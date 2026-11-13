/** Pure model of the command palette (DESIGN.md 6.10): groups, filter, cap and match segments. */

export type PaletteGroupId = "actions" | "profiles" | "skills" | "agents" | "mcp";
export type PaletteAction = "doctor" | "new-profile" | "rescan-library";
export type PaletteTarget =
  | { kind: "action"; action: PaletteAction }
  | { kind: "profile"; name: string }
  | { kind: "library"; itemKind: "skill" | "agent" | "mcp"; name: string };

export interface PaletteEntry {
  id: string;
  group: PaletteGroupId;
  label: string;
  hint?: string;
  target: PaletteTarget;
}
export interface PaletteGroup {
  id: PaletteGroupId;
  title: string;
  entries: PaletteEntry[];
}
export interface PaletteSource {
  actions: PaletteAction[];
  profiles: { name: string; skills: number; agents: number; mcp: number }[];
  library: { kind: string; name: string; bytes: number }[];
}
export interface Segment {
  text: string;
  match: boolean;
}

export const GROUP_CAP = 4;

const groupOrder: { id: PaletteGroupId; title: string }[] = [
  { id: "actions", title: "Actions" },
  { id: "profiles", title: "Profiles" },
  { id: "skills", title: "Skills" },
  { id: "agents", title: "Agents" },
  { id: "mcp", title: "MCP servers" },
];
const actionLabels: Record<PaletteAction, string> = {
  doctor: "Run Doctor check",
  "new-profile": "Create new profile",
  "rescan-library": "Rescan library",
};
const libraryGroups = { skill: "skills", agent: "agents", mcp: "mcp" } as const;

const count = (value: number, noun: string) =>
  `${value} ${noun}${value === 1 ? "" : "s"}`;

export function buildEntries(source: PaletteSource): PaletteEntry[] {
  const entries: PaletteEntry[] = source.actions.map((action) => ({
    id: `action:${action}`,
    group: "actions",
    label: actionLabels[action],
    target: { kind: "action", action },
  }));
  for (const profile of source.profiles)
    entries.push({
      id: `profile:${profile.name}`,
      group: "profiles",
      label: profile.name,
      hint: `${count(profile.skills, "skill")} · ${count(profile.mcp, "MCP server")}`,
      target: { kind: "profile", name: profile.name },
    });
  for (const item of source.library) {
    if (item.kind !== "skill" && item.kind !== "agent" && item.kind !== "mcp")
      continue;
    entries.push({
      id: `${item.kind}:${item.name}`,
      group: libraryGroups[item.kind],
      label: item.name,
      hint: item.kind === "mcp" ? undefined : `${item.bytes.toLocaleString("en-US")} B`,
      target: { kind: "library", itemKind: item.kind, name: item.name },
    });
  }
  return entries;
}

/** Case-insensitive substring match on the label. An empty query shows up to GROUP_CAP per group. */
export function filterGroups(entries: PaletteEntry[], query: string): PaletteGroup[] {
  const needle = query.trim().toLowerCase();
  return groupOrder
    .map(({ id, title }) => {
      const matches = entries.filter(
        (entry) => entry.group === id && entry.label.toLowerCase().includes(needle),
      );
      return { id, title, entries: needle ? matches : matches.slice(0, GROUP_CAP) };
    })
    .filter((group) => group.entries.length > 0);
}

/** Splits a label into plain and matching parts. Only the first occurrence is marked. */
export function splitMatch(label: string, query: string): Segment[] {
  const needle = query.trim().toLowerCase();
  const start = needle ? label.toLowerCase().indexOf(needle) : -1;
  if (start < 0) return [{ text: label, match: false }];
  const end = start + needle.length;
  return [
    { text: label.slice(0, start), match: false },
    { text: label.slice(start, end), match: true },
    { text: label.slice(end), match: false },
  ].filter((segment) => segment.text !== "");
}

export const isMac = typeof navigator !== "undefined" && /mac/i.test(navigator.platform);
