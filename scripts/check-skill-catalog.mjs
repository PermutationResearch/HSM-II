#!/usr/bin/env node
// Reject divergent duplicate SKILL.md entries before the runtime's first-root-wins
// behavior can silently select one. Run with no arguments to audit the repository
// roots in the same precedence order used by scripts/company-os-up.sh.

import { createHash } from "node:crypto";
import { readdir, readFile, readlink, realpath, stat } from "node:fs/promises";
import { basename, relative, resolve, sep } from "node:path";
import process from "node:process";

const REPO_ROOT = resolve(import.meta.dirname, "..");
export const DEFAULT_ROOTS = ["skills", ".agents/skills", ".claude/skills"];

function normalizedPath(path) {
  return path.split(sep).join("/");
}

async function collectSkillFiles(root) {
  const files = [];
  const brokenLinks = [];
  const pending = [root];
  const visitedDirectories = new Set();
  while (pending.length > 0) {
    const directory = pending.pop();
    let resolvedDirectory;
    try {
      resolvedDirectory = await realpath(directory);
    } catch (error) {
      if (error.code === "ENOENT") continue;
      throw error;
    }
    if (visitedDirectories.has(resolvedDirectory)) continue;
    visitedDirectories.add(resolvedDirectory);
    let entries;
    try {
      entries = await readdir(directory, { withFileTypes: true });
    } catch (error) {
      if (error.code === "ENOENT") continue;
      throw error;
    }
    for (const entry of entries) {
      const path = resolve(directory, entry.name);
      let info = entry;
      if (entry.isSymbolicLink()) {
        try {
          info = await stat(path);
        } catch (error) {
          if (error.code !== "ENOENT") throw error;
          brokenLinks.push(path);
          continue;
        }
      }
      if (info.isDirectory()) pending.push(path);
      else if (info.isFile() && entry.name === "SKILL.md") files.push(path);
    }
  }
  return { files: files.sort(), brokenLinks: brokenLinks.sort() };
}

// Third-party skills recorded in skills-lock.json are installed on demand, so a
// link to one that is not installed is expected. Any other broken link is an error.
async function lockedSkillNames(repoRoot) {
  try {
    const lock = JSON.parse(await readFile(resolve(repoRoot, "skills-lock.json"), "utf8"));
    return new Set(Object.keys(lock.skills ?? {}));
  } catch (error) {
    if (error.code === "ENOENT") return new Set();
    throw error;
  }
}

function declaredName(markdown) {
  const frontmatter = /^---\r?\n([\s\S]*?)\r?\n---(?:\r?\n|$)/.exec(markdown);
  if (!frontmatter) return null;
  const field = /^name:\s*(.*?)\s*$/m.exec(frontmatter[1]);
  return field?.[1].replace(/^['"]|['"]$/g, "").trim() || null;
}

function digest(bytes) {
  return createHash("sha256").update(bytes).digest("hex");
}

function divergentGroups(entries, key) {
  const groups = new Map();
  for (const entry of entries) {
    const identity = key(entry);
    if (!identity) continue;
    const group = groups.get(identity) ?? [];
    group.push(entry);
    groups.set(identity, group);
  }
  return [...groups.entries()]
    .filter(([, group]) => group.length > 1 && new Set(group.map((entry) => entry.sha256)).size > 1)
    .map(([identity, group]) => ({ identity, canonical: group[0], shadows: group.slice(1) }));
}

export async function auditSkillCatalog(rootArguments = DEFAULT_ROOTS, repoRoot = REPO_ROOT) {
  const roots = rootArguments.map((root) => resolve(repoRoot, root));
  const locked = await lockedSkillNames(repoRoot);
  const entries = [];
  const notInstalled = [];
  const brokenLinks = [];
  for (const root of roots) {
    const found = await collectSkillFiles(root);
    for (const link of found.brokenLinks) {
      const record = {
        path: normalizedPath(relative(repoRoot, link)),
        target: await readlink(link),
      };
      (locked.has(basename(link)) ? notInstalled : brokenLinks).push(record);
    }
    for (const file of found.files) {
      const bytes = await readFile(file);
      entries.push({
        root: normalizedPath(relative(repoRoot, root)),
        path: normalizedPath(relative(repoRoot, file)),
        slug: normalizedPath(relative(root, resolve(file, ".."))),
        name: declaredName(bytes.toString("utf8")),
        sha256: digest(bytes),
      });
    }
  }
  return {
    roots: roots.map((root) => normalizedPath(relative(repoRoot, root))),
    discovered: entries.length,
    unique_runtime_slugs: new Set(entries.map((entry) => entry.slug)).size,
    not_installed: notInstalled,
    broken_links: brokenLinks,
    duplicate_runtime_slugs: divergentGroups(entries, (entry) => entry.slug),
    duplicate_declared_names: divergentGroups(entries, (entry) => entry.name),
  };
}

function parseArguments(argv) {
  const roots = [];
  for (let index = 0; index < argv.length; index += 1) {
    if (argv[index] === "--root") {
      const root = argv[index + 1];
      if (!root) throw new Error("--root requires a path");
      roots.push(root);
      index += 1;
    } else if (argv[index] === "--help" || argv[index] === "-h") {
      return { help: true, roots: [] };
    } else {
      throw new Error(`unknown argument: ${argv[index]}`);
    }
  }
  return { help: false, roots: roots.length > 0 ? roots : DEFAULT_ROOTS };
}

function formatConflict(kind, conflict) {
  const paths = [conflict.canonical, ...conflict.shadows]
    .map((entry) => `${entry.path} (${entry.sha256.slice(0, 12)})`)
    .join(", ");
  return `${kind} ${conflict.identity}: canonical ${conflict.canonical.path}; divergent copies: ${paths}`;
}

async function main() {
  const { help, roots } = parseArguments(process.argv.slice(2));
  if (help) {
    console.log("usage: node scripts/check-skill-catalog.mjs [--root <skill-root>]...");
    return;
  }
  const report = await auditSkillCatalog(roots);
  const conflicts = [
    ...report.broken_links.map((link) => `broken link ${link.path} -> ${link.target}`),
    ...report.duplicate_runtime_slugs.map((conflict) =>
      formatConflict("duplicate runtime slug", conflict),
    ),
    ...report.duplicate_declared_names.map((conflict) =>
      formatConflict("duplicate declared name", conflict),
    ),
  ];
  console.log(
    JSON.stringify({
      roots: report.roots,
      discovered: report.discovered,
      unique_runtime_slugs: report.unique_runtime_slugs,
      not_installed: report.not_installed.length,
      broken_links: report.broken_links.length,
      divergent_duplicate_runtime_slugs: report.duplicate_runtime_slugs.length,
      divergent_duplicate_declared_names: report.duplicate_declared_names.length,
    }),
  );
  if (conflicts.length > 0) {
    for (const conflict of conflicts) console.error(`skill catalog conflict: ${conflict}`);
    process.exitCode = 1;
  }
}

if (import.meta.url === `file://${process.argv[1]}`) {
  main().catch((error) => {
    console.error(`skill catalog check failed: ${error.message}`);
    process.exit(1);
  });
}
