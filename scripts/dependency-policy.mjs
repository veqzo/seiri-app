import { parse } from "yaml";

export function checkReviewedWarnings(warnings, reviewed, today) {
  const findings = [];
  for (const [kind, items] of Object.entries(warnings))
    for (const item of items) {
      const review = reviewed.find(
        (record) =>
          record.kind === kind &&
          record.id === item.advisory.id &&
          record.package === item.package.name &&
          record.version === item.package.version,
      );
      const date =
        review && /^\d{4}-\d{2}-\d{2}$/.test(review.expires)
          ? new Date(`${review.expires}T00:00:00Z`)
          : null;
      const validDate =
        date &&
        Number.isFinite(date.getTime()) &&
        date.toISOString().slice(0, 10) === review.expires;
      if (
        !review ||
        !review.reason?.trim() ||
        !validDate ||
        review.expires <= today
      )
        findings.push(
          `Unreviewed or expired Rust warning: ${item.advisory.id} ${item.package.name}@${item.package.version}`,
        );
    }
  return findings;
}

export function checkPackageNames(packages, approved, banned) {
  const findings = [];
  for (const { ecosystem, name } of packages) {
    if (banned[ecosystem].some((pattern) => new RegExp(pattern).test(name))) {
      findings.push(`Forbidden model SDK: ${ecosystem}:${name}`);
    } else if (!approved[ecosystem].includes(name)) {
      findings.push(`Unreviewed package: ${ecosystem}:${name}`);
    }
  }
  return [...new Set(findings)].sort();
}

export function npmPackageNames(lock) {
  if (lock.lockfileVersion !== 3 || !lock.packages)
    throw new Error("Expected npm lockfile v3");
  return Object.entries(lock.packages).map(([path, pkg]) => {
    if (pkg.link) {
      const target = pkg.resolved;
      if (
        typeof target !== "string" ||
        target.startsWith("/") ||
        target.includes("\\") ||
        target.split("/").includes("..") ||
        !lock.packages[target]?.name
      )
        throw new Error(`Unapproved workspace link: ${path}`);
      return { ecosystem: "npm", name: lock.packages[target].name };
    }
    if (!path.includes("node_modules/")) {
      if (!pkg.name) throw new Error(`Unnamed workspace package: ${path}`);
      return { ecosystem: "npm", name: pkg.name };
    }
    const name = pkg.name || path.split("node_modules/").at(-1);
    const parent =
      lock.packages[path.slice(0, path.lastIndexOf("/node_modules/"))];
    if (pkg.resolved) {
      const url = new URL(pkg.resolved);
      const identity = decodeURIComponent(url.pathname).match(
        /^\/((?:@[^/]+\/)?[^/]+)\/-\/[^/]+\.tgz$/,
      )?.[1];
      if (
        url.origin !== "https://registry.npmjs.org" ||
        url.username ||
        url.password ||
        url.search ||
        url.hash ||
        !identity
      )
        throw new Error(`Unapproved npm package source: ${path}`);
      if (pkg.name && pkg.name !== identity)
        throw new Error(`Inconsistent npm package identity: ${path}`);
      return { ecosystem: "npm", name: identity };
    }
    const bundledInRegistryPackage =
      !pkg.resolved &&
      pkg.inBundle === true &&
      parent?.resolved?.startsWith("https://registry.npmjs.org/") &&
      parent.bundleDependencies?.includes(name);
    if (!bundledInRegistryPackage)
      throw new Error(`Unapproved npm package source: ${path}`);
    return { ecosystem: "npm", name };
  });
}

export function checkActions(source) {
  const findings = [];
  function visit(value) {
    if (Array.isArray(value)) return value.forEach(visit);
    if (!value || typeof value !== "object") return;
    for (const [key, child] of Object.entries(value)) {
      if (key === "uses") {
        if (
          typeof child !== "string" ||
          (!/^[\w.-]+\/[\w./-]+@[a-f0-9]{40}$/i.test(child) &&
            !/^docker:\/\/.+@sha256:[a-f0-9]{64}$/i.test(child))
        ) {
          findings.push(`Unpinned action: ${String(child)}`);
        }
      } else visit(child);
    }
  }
  visit(parse(source, { uniqueKeys: true, maxAliasCount: 0 }));
  return findings;
}
