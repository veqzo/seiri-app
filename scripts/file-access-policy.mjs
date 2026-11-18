// Static P1-AC6 check: credential files are never named, and agent-folder content is
// read only through the guarded no-follow reader in `crates/core/src/safe_fs.rs`.
import { readdir, readFile } from "node:fs/promises";
import { join, relative, sep } from "node:path";

/** Rust source roots that ship in the app. Tests, examples and benches do not ship. */
export const sourceRoots = ["crates", "apps/desktop/src-tauri/src"];

/** Credential file names from the adapter pages. They must not appear in shipped code. */
export const credentialNames = [/credentials\.json/i];

const PATH_READ = String.raw`\.read\s*\((?!\s*&mut\b)(?!true\))`;

/** Path-taking content reads and ambient file access that bypass the guard. */
export const unguardedReads = [
  /\bfs::(read|read_to_string|copy)\s*(\(|::<)/,
  /\buse\s+std::fs::[^;]*\b(read|read_to_string|copy|File|OpenOptions)\b/,
  /\bfs_err::/,
  /\bFile::(open|options)\b/,
  /\.read_to_string\s*\(/,
  /\.read\(true\)/,
  new RegExp(PATH_READ),
  /\.open(_with)?\s*\(/,
  /::open\s*\(/,
  /\b(open_ambient_dir|ambient_authority)\b/,
];

/**
 * Files allowed to use unguarded reads, with the reason and the allowed pattern
 * sources (`all` or a list). Keep this list short and narrow.
 */
export const allowedReaders = new Map([
  [
    "crates/core/src/safe_fs.rs",
    { reason: "the guarded reader itself", allow: "all" },
  ],
  [
    "crates/core/src/profile_store.rs",
    {
      reason: "reads only Seiri-owned ~/.seiri/profiles",
      allow: [
        String.raw`\buse\s+std::fs::[^;]*\b(read|read_to_string|copy|File|OpenOptions)\b`,
        String.raw`\bFile::(open|options)\b`,
        String.raw`\.read_to_string\s*\(`,
        String.raw`\.open(_with)?\s*\(`,
        String.raw`::open\s*\(`,
      ],
    },
  ],
  [
    "crates/core/src/file_transactions.rs",
    {
      reason:
        "self.read delegates to safe_fs; Self::open opens roots through safe_fs",
      allow: [
        String.raw`\.open(_with)?\s*\(`,
        String.raw`::open\s*\(`,
        PATH_READ,
      ],
    },
  ],
  [
    "crates/core/src/file_transactions/fs_ops.rs",
    {
      reason: "no-follow open of the fixed activation lock and exclusive temporary files; no content reads",
      allow: [String.raw`\.read\(true\)`, String.raw`\.open(_with)?\s*\(`],
    },
  ],
  [
    "crates/core/src/file_transactions/codex.rs",
    {
      reason: "Self::open opens guarded roots; self.read delegates to safe_fs; exclusive fixed Codex temporary creation",
      allow: [String.raw`::open\s*\(`, String.raw`\.open(_with)?\s*\(`, PATH_READ],
    },
  ],
  [
    "crates/core/src/file_transactions/antigravity.rs",
    {
      reason: "Self::open opens the guarded Seiri roots; root.open_with creates the exclusive no-follow owner-only reserved temporary (write only); content reads use safe_fs",
      allow: [String.raw`::open\s*\(`, String.raw`\.open(_with)?\s*\(`],
    },
  ],
  [
    "crates/core/src/file_transactions/group.rs",
    { reason: "FileTransactions::read uses safe_fs", allow: [PATH_READ] },
  ],
  [
    "crates/core/src/file_transactions/mcp_config.rs",
    {
      reason: "backup_crypto::open decrypts bytes in memory; ~/.claude.json reads use safe_fs",
      allow: [String.raw`::open\s*\(`],
    },
  ],
  [
    "crates/core/src/activation_apply/codex_mcp.rs",
    { reason: "FileTransactions::read uses safe_fs", allow: [PATH_READ] },
  ],
  [
    "crates/core/src/activation_apply/group.rs",
    { reason: "FileTransactions::read uses safe_fs", allow: [PATH_READ] },
  ],
  [
    "crates/core/src/activation_apply/codex_state.rs",
    { reason: "FileTransactions::read uses safe_fs", allow: [PATH_READ] },
  ],
  [
    "crates/core/src/activation_apply/codex_profile.rs",
    { reason: "FileTransactions::read uses safe_fs", allow: [PATH_READ] },
  ],
  [
    "crates/core/src/activation_apply/antigravity_profile.rs",
    { reason: "FileTransactions::read uses safe_fs", allow: [PATH_READ] },
  ],
  [
    "crates/core/src/activation_apply/antigravity_undo.rs",
    { reason: "FileTransactions::read uses safe_fs", allow: [PATH_READ] },
  ],
  [
    "crates/core/src/activation_apply/codex_undo.rs",
    { reason: "FileTransactions::read uses safe_fs", allow: [PATH_READ] },
  ],
  [
    "crates/core/src/activation_apply/mcp.rs",
    {
      reason: "FileTransactions::read uses safe_fs",
      allow: [PATH_READ],
    },
  ],
  [
    "crates/core/src/activation_apply/release.rs",
    {
      reason: "FileTransactions::read uses safe_fs",
      allow: [PATH_READ],
    },
  ],
  [
    "crates/core/src/activation_apply/links.rs",
    {
      reason: "FileTransactions::open and FileTransactions::read use safe_fs",
      allow: [String.raw`::open\s*\(`, PATH_READ],
    },
  ],
  [
    "crates/core/src/activation_apply.rs",
    {
      reason: "FileTransactions::open and FileTransactions::read use safe_fs",
      allow: [PATH_READ],
    },
  ],
  [
    "crates/core/src/activation_apply/project.rs",
    {
      reason: "FileTransactions::open and FileTransactions::read use safe_fs",
      allow: [String.raw`::open\s*\(`, PATH_READ],
    },
  ],
  [
    "crates/core/src/file_transactions/project.rs",
    {
      reason: "Self::open opens roots through safe_fs; self.read delegates to safe_fs",
      allow: [String.raw`::open\s*\(`, PATH_READ],
    },
  ],
  [
    "crates/core/src/mcp.rs",
    {
      reason: "SecretReader::read reads the OS keyring, not a file",
      allow: [PATH_READ],
    },
  ],
  [
    "crates/core/src/mcp/codex.rs",
    {
      reason: "SecretReader::read reads the OS keyring, not a file",
      allow: [PATH_READ],
    },
  ],
  [
    "apps/desktop/src-tauri/src/activation_smoke.rs",
    {
      reason: "FileTransactions::open uses safe_fs",
      allow: [String.raw`::open\s*\(`],
    },
  ],
]);

function allowed(path, pattern) {
  const entry = allowedReaders.get(path);
  return (
    entry !== undefined &&
    (entry.allow === "all" || entry.allow.includes(pattern.source))
  );
}

/**
 * Removes comment lines and top-level `#[cfg(test)]` items, which do not ship.
 * An item ends at `;` or when its braces balance. An unbalanced item keeps the
 * rest of the file, so a failed strip never hides shipped code.
 */
export function shippedCode(source) {
  const lines = source.split(/\r?\n/);
  const kept = [];
  for (let index = 0; index < lines.length; index += 1) {
    const line = lines[index];
    if (line.startsWith("#[cfg(test)]")) {
      const end = itemEnd(lines, index + 1);
      if (end !== -1) {
        index = end;
        continue;
      }
    }
    if (line.trimStart().startsWith("//")) continue;
    kept.push(line);
  }
  return kept.join("\n");
}

function itemEnd(lines, start) {
  let depth = 0;
  let opened = false;
  for (let index = start; index < lines.length; index += 1) {
    const code = lines[index].replace(/\/\/.*$/, "");
    for (const char of code) {
      if (char === "{") {
        depth += 1;
        opened = true;
      } else if (char === "}") {
        depth -= 1;
        if (depth < 0) return -1;
      }
    }
    if (opened && depth === 0) {
      // A `use a::{ .. };` item ends at its semicolon, not at the closing brace.
      return code.trimEnd().endsWith("}") || code.trimEnd().endsWith("};")
        ? index
        : -1;
    }
    if (!opened && code.trimEnd().endsWith(";")) return index;
  }
  return -1;
}

/** Returns one finding per violation; an empty list passes. */
export function checkFileAccess(files) {
  const findings = [];
  for (const { path, source } of files) {
    const code = shippedCode(source);
    for (const pattern of credentialNames) {
      if (pattern.test(code)) findings.push(`${path}: names a credential file`);
    }
    for (const pattern of unguardedReads) {
      if (pattern.test(code) && !allowed(path, pattern)) {
        findings.push(
          `${path}: unguarded content read ${pattern}; use safe_fs`,
        );
      }
    }
  }
  return findings;
}

async function* rustFiles(root, dir) {
  for (const entry of await readdir(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) {
      if (["tests", "examples", "benches", "target"].includes(entry.name))
        continue;
      yield* rustFiles(root, path);
    } else if (entry.name.endsWith(".rs") && entry.name !== "tests.rs") {
      yield relative(root, path).split(sep).join("/");
    }
  }
}

/** Reads every shipped Rust source below the repo root. */
export async function collectSources(root) {
  const files = [];
  for (const sourceRoot of sourceRoots) {
    for await (const path of rustFiles(root, join(root, sourceRoot))) {
      files.push({ path, source: await readFile(join(root, path), "utf8") });
    }
  }
  return files;
}
