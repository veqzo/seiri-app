import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import {
  checkActions,
  checkPackageNames,
  npmPackageNames,
  checkReviewedWarnings,
} from "./dependency-policy.mjs";

const banned = JSON.parse(
  await readFile(new URL("../security/model-sdk-policy.json", import.meta.url)),
);
test("model SDK deny wins even over an approved name", () => {
  for (const [ecosystem, name] of [
    ["npm", "openai"],
    ["npm", "@ai-sdk/openai"],
    ["cargo", "async-openai"],
  ]) {
    assert.match(
      checkPackageNames(
        [{ ecosystem, name }],
        { npm: [name], cargo: [name] },
        banned,
      )[0],
      /Forbidden model SDK/,
    );
  }
});
test("unknown packages require review; MCP protocol SDK stays allowed", () => {
  assert.match(
    checkPackageNames(
      [{ ecosystem: "npm", name: "unknown-model-wrapper" }],
      { npm: [], cargo: [] },
      banned,
    )[0],
    /Unreviewed/,
  );
  assert.deepEqual(
    checkPackageNames(
      [{ ecosystem: "npm", name: "@modelcontextprotocol/sdk" }],
      { npm: ["@modelcontextprotocol/sdk"], cargo: [] },
      banned,
    ),
    [],
  );
});
test("npm aliases reveal the original SDK name and non-registry sources are rejected", () => {
  const lock = {
    lockfileVersion: 3,
    packages: {
      "node_modules/innocent": {
        name: "openai",
        resolved: "https://registry.npmjs.org/openai/-/openai-1.0.0.tgz",
      },
    },
  };
  assert.equal(npmPackageNames(lock)[0].name, "openai");
  lock.packages["node_modules/innocent"].resolved =
    "https://example.com/client.tgz";
  assert.throws(() => npmPackageNames(lock), /Unapproved/);
});
test("mutable refs fail even in YAML flow syntax and quoted keys", () => {
  assert.match(
    checkActions(
      'jobs: { test: { steps: [{"uses": "actions/checkout@main"}] } }',
    )[0],
    /Unpinned/,
  );
  assert.deepEqual(
    checkActions(
      `jobs:\n  test:\n    steps:\n      - uses: actions/checkout@${"a".repeat(40)}\n`,
    ),
    [],
  );
  assert.match(checkActions("steps: [{uses: ./local-action}]")[0], /Unpinned/);
  assert.throws(() => checkActions("jobs: {}\njobs: {}"));
});

test("bundled packages require a named parent registry tarball", () => {
  const lock = {
    lockfileVersion: 3,
    packages: {
      "node_modules/parent": {
        resolved: "https://registry.npmjs.org/parent/-/parent-1.0.0.tgz",
        bundleDependencies: ["child"],
      },
      "node_modules/parent/node_modules/child": { inBundle: true },
    },
  };
  assert.equal(npmPackageNames(lock).length, 2);
  lock.packages["node_modules/parent"].bundleDependencies = [];
  assert.throws(() => npmPackageNames(lock), /Unapproved/);
});

test("local workspaces and registry tarballs cannot hide model SDK identities", () => {
  const workspace = {
    lockfileVersion: 3,
    packages: {
      "apps/client": { name: "openai" },
      "node_modules/innocent": { link: true, resolved: "apps/client" },
    },
  };
  assert.ok(npmPackageNames(workspace).some((pkg) => pkg.name === "openai"));
  const tarball = {
    lockfileVersion: 3,
    packages: {
      "node_modules/lodash": {
        version: "6.0.0",
        resolved: "https://registry.npmjs.org/openai/-/openai-6.0.0.tgz",
      },
    },
  };
  const names = npmPackageNames(tarball);
  assert.match(
    checkPackageNames(names, { npm: ["lodash"], cargo: [] }, banned)[0],
    /Forbidden model SDK/,
  );
  tarball.packages["node_modules/lodash"].resolved =
    "https://registry.npmjs.org/@anthropic-ai/sdk/-/sdk-1.0.0.tgz";
  assert.equal(npmPackageNames(tarball)[0].name, "@anthropic-ai/sdk");
  tarball.packages["node_modules/lodash"].name = "lodash";
  assert.throws(() => npmPackageNames(tarball), /Inconsistent/);
  const unknown = {
    lockfileVersion: 3,
    packages: { "apps/unknown": { name: "new-workspace-client" } },
  };
  assert.match(
    checkPackageNames(
      npmPackageNames(unknown),
      { npm: [], cargo: [] },
      banned,
    )[0],
    /Unreviewed/,
  );
  assert.throws(
    () =>
      npmPackageNames({
        lockfileVersion: 3,
        packages: {
          "node_modules/local": { link: true, resolved: "../outside" },
        },
      }),
    /workspace/,
  );
});

test("Rust informational reviews are exact, dated and cannot cover changed packages", () => {
  const warnings = {
    unsound: [
      {
        advisory: { id: "RUSTSEC-TEST" },
        package: { name: "binding", version: "1.0.0" },
      },
    ],
  };
  const reviewed = [
    {
      kind: "unsound",
      id: "RUSTSEC-TEST",
      package: "binding",
      version: "1.0.0",
      expires: "2026-12-10",
      reason: "Review fixture",
    },
  ];
  assert.deepEqual(checkReviewedWarnings(warnings, reviewed, "2026-11-10"), []);
  assert.match(
    checkReviewedWarnings(warnings, reviewed, "2026-12-10")[0],
    /expired/,
  );
  reviewed[0].expires = "2026-99-99";
  assert.match(
    checkReviewedWarnings(warnings, reviewed, "2026-11-10")[0],
    /expired/,
  );
  reviewed[0].expires = "2026-12-10";
  warnings.unsound[0].package.version = "1.0.1";
  assert.match(
    checkReviewedWarnings(warnings, reviewed, "2026-11-10")[0],
    /Unreviewed/,
  );
});
