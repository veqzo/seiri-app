import test from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { checkFileAccess, collectSources } from "./file-access-policy.mjs";

const root = fileURLToPath(new URL("../", import.meta.url));
const at = (source) => [{ path: "crates/core/src/x.rs", source }];

test("shipped Rust code never names a credential file or reads around safe_fs", async () => {
  const files = await collectSources(root);
  assert.ok(files.some((file) => file.path === "crates/core/src/safe_fs.rs"));
  assert.deepEqual(checkFileAccess(files), []);
});

test("the check rejects a credential name, even in the allowed reader", () => {
  const findings = checkFileAccess([
    ...at('let p = home.join(".claude/.credentials.json");'),
    {
      path: "crates/core/src/safe_fs.rs",
      source: 'const C: &str = ".CREDENTIALS.JSON";',
    },
  ]);
  assert.equal(findings.length, 2);
});

test("the check rejects unguarded std, cap-std and ambient reads", () => {
  for (const source of [
    "let b = std::fs::read(path)?;",
    "let s = fs::read_to_string(&p)?;",
    "fs::copy(a, b)?;",
    "let b = fs::read::<&Path>(p)?;",
    "use std::fs::read as load;",
    "let b = fs_err::read(p)?;",
    "let f = File::open(p)?;",
    "let o = std::fs::File::options();",
    "let s = dir.read_to_string(name)?;",
    "options.read(true);",
    "let b = dir.read(name)?;",
    "let f = dir.open(name)?;",
    "let f = dir.open_with(name, &o)?;",
    "let c = Connection::open(p)?;",
    "let d = Dir::open_ambient_dir(p, a)?;",
  ]) {
    assert.ok(checkFileAccess(at(source)).length >= 1, source);
  }
});

test("reading a buffer from an open handle is not a path read", () => {
  assert.deepEqual(checkFileAccess(at("reader.read(&mut buf)?;")), []);
});

test("test items and comments do not ship and are ignored", () => {
  const source = [
    "// never opens .credentials.json",
    "fn ok() {}",
    "#[cfg(test)]",
    "mod tests {",
    '    fn t() { std::fs::read("x").unwrap(); }',
    "}",
    "#[cfg(test)]",
    "mod more;",
    "#[cfg(test)]",
    "use a::{",
    "    b,",
    "};",
  ].join("\n");
  assert.deepEqual(checkFileAccess(at(source)), []);
});

test("a test item never hides the shipped code after it", () => {
  for (const lines of [
    [
      "#[cfg(test)]",
      "use a::{",
      "    b,",
      "};",
      "fn f() { std::fs::read(p); }",
    ],
    ["#[cfg(test)]", "fn t() {}", "fn f() { std::fs::read(p); }"],
    ["#[cfg(test)]", "mod tests {", "fn f() { std::fs::read(p); }"],
  ]) {
    assert.equal(
      checkFileAccess(at(lines.join("\n"))).length,
      1,
      lines.join(" | "),
    );
  }
});

test("a narrow allowance covers only its listed pattern", () => {
  const path = "crates/core/src/file_transactions/fs_ops.rs";
  assert.deepEqual(
    checkFileAccess([{ path, source: "options.read(true);" }]),
    [],
  );
  assert.equal(
    checkFileAccess([{ path, source: "std::fs::read(p)?;" }]).length,
    1,
  );
  const store = "crates/core/src/profile_store.rs";
  assert.equal(
    checkFileAccess([{ path: store, source: "std::fs::read(p)?;" }]).length,
    1,
  );
});
