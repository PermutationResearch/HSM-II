#!/usr/bin/env node

import { createHash } from "node:crypto";
import { existsSync, readFileSync, readlinkSync, readdirSync, writeFileSync } from "node:fs";
import { resolve, relative, sep } from "node:path";
import { execFileSync } from "node:child_process";

export const RELEASE_MANIFEST_SCHEMA = "hsm.company_os.release_manifest.v1";
export const DEFAULT_PROVIDER_CONFIG = "config/company-os-truth.json";
export const DEFAULT_RUNTIME_POLICY_SOURCE = "config/company_os_harness/active-policy.example.json";
export const DEFAULT_MCP_LOCK = "services/company-os-mcp-server/bun.lock";
export const DEFAULT_VELORA_PACK = "packs/gestion-velora-property-management/manifest.json";
export const ROOT_CARGO_LOCK = "Cargo.lock";
export const DESKTOP_CARGO_LOCK = "external/company-os-desktop/Cargo.lock";

function fail(message) {
  throw new Error(message);
}

function git(root, args) {
  try {
    // The index listing of this repository is larger than Node's 1 MiB default.
    return execFileSync("git", ["-C", root, ...args], {
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
    }).trim();
  } catch (error) {
    const detail = error?.stderr?.toString().trim() || error?.message || String(error);
    fail(`git ${args.join(" ")} failed in ${root}: ${detail}`);
  }
}

function sha256(bytes) {
  return `sha256:${createHash("sha256").update(bytes).digest("hex")}`;
}

function sortJson(value) {
  if (Array.isArray(value)) return value.map(sortJson);
  if (value && typeof value === "object") {
    return Object.fromEntries(
      Object.keys(value)
        .sort()
        .map((key) => [key, sortJson(value[key])]),
    );
  }
  return value;
}

export function stableJson(value) {
  return `${JSON.stringify(sortJson(value), null, 2)}\n`;
}

function normalizePath(path) {
  return path.split(sep).join("/");
}

function fileDigest(root, path) {
  const absolute = resolve(root, path);
  if (!existsSync(absolute)) fail(`required release input is missing: ${path}`);
  return sha256(readFileSync(absolute));
}

function readJson(root, path) {
  try {
    return JSON.parse(readFileSync(resolve(root, path), "utf8"));
  } catch (error) {
    fail(`required JSON release input is invalid: ${path}: ${error.message}`);
  }
}

function repoState(root, label, { allowDirty }) {
  if (!existsSync(resolve(root, ".git"))) fail(`${label} repository is missing: ${root}`);
  const commit = git(root, ["rev-parse", "--verify", "HEAD"]);
  const status = git(root, ["status", "--porcelain=v1", "--untracked-files=all"]);
  const dirty = status.length > 0;
  if (dirty && !allowDirty) {
    const details = status.split("\n").slice(0, 12).join("; ");
    fail(`${label} repository is dirty; release readiness requires a clean tree (${details})`);
  }
  return {
    path: normalizePath(relative(process.cwd(), root) || "."),
    commit,
    dirty,
    status: status ? status.split("\n") : [],
  };
}

function rootTreeDigest(root) {
  const entries = git(root, ["ls-files", "--stage", "-z"]);
  const hash = createHash("sha256");
  const records = entries ? entries.split("\0").filter(Boolean) : [];
  for (const record of records) {
    const match = record.match(/^(\d+) ([0-9a-f]+) \d+\t([\s\S]+)$/);
    if (!match) fail(`unable to parse git index entry: ${record}`);
    const [, mode, objectId, path] = match;
    hash.update(`${mode} ${path}\0`, "utf8");
    if (mode === "160000") {
      hash.update(`${objectId}\0`, "utf8");
    } else if (mode === "120000") {
      hash.update(`${readlinkSync(resolve(root, path))}\0`, "utf8");
    } else {
      hash.update(readFileSync(resolve(root, path)));
      hash.update("\0", "utf8");
    }
  }
  return `sha256:${hash.digest("hex")}`;
}

function latestMigration(root) {
  const migrationDir = resolve(root, "migrations");
  const files = readdirSync(migrationDir)
    .filter((name) => name.endsWith(".sql"))
    .sort();
  if (files.length === 0) fail("no SQL migrations found");
  return {
    path: normalizePath(relative(root, resolve(migrationDir, files.at(-1)))),
    filename: files.at(-1),
    count: files.length,
  };
}

export function buildReleaseManifest({
  rootDir = process.cwd(),
  allowDirty = false,
  readinessReportId = null,
} = {}) {
  const root = resolve(rootDir);
  const desktopRoot = resolve(root, "external/company-os-desktop");
  const sdkRoot = resolve(root, "company-os-sdk");
  const providerConfig = readJson(root, DEFAULT_PROVIDER_CONFIG);
  const policyExample = readJson(root, DEFAULT_RUNTIME_POLICY_SOURCE);
  const pack = readJson(root, DEFAULT_VELORA_PACK);
  const rootState = repoState(root, "root", { allowDirty });
  const desktopState = repoState(desktopRoot, "desktop", { allowDirty });
  const sdkState = repoState(sdkRoot, "SDK", { allowDirty });
  const mcpLockDigest = fileDigest(root, DEFAULT_MCP_LOCK);
  const providerConfigDigest = fileDigest(root, DEFAULT_PROVIDER_CONFIG);
  const policyDigest = fileDigest(root, DEFAULT_RUNTIME_POLICY_SOURCE);
  const packDigest = fileDigest(root, DEFAULT_VELORA_PACK);
  const rootCargoLockDigest = fileDigest(root, ROOT_CARGO_LOCK);
  const desktopCargoLockDigest = fileDigest(root, DESKTOP_CARGO_LOCK);
  const migration = latestMigration(root);
  const dirty = rootState.dirty || desktopState.dirty || sdkState.dirty;
  const manifest = {
    schema: RELEASE_MANIFEST_SCHEMA,
    release: "company-os-v1",
    readiness_report_id: readinessReportId,
    source: {
      root: rootState,
      desktop: desktopState,
      sdk: sdkState,
      dirty,
      tree_digest: rootTreeDigest(root),
    },
    contracts: {
      cargo_locks: {
        root: { path: ROOT_CARGO_LOCK, sha256: rootCargoLockDigest },
        desktop: { path: DESKTOP_CARGO_LOCK, sha256: desktopCargoLockDigest },
      },
      mcp_lock: { path: DEFAULT_MCP_LOCK, sha256: mcpLockDigest },
      runtime_policy: {
        path: DEFAULT_RUNTIME_POLICY_SOURCE,
        schema: policyExample.schema ?? null,
        sha256: policyDigest,
      },
      provider_config: {
        path: DEFAULT_PROVIDER_CONFIG,
        schema: providerConfig.schema ?? null,
        provider:
          providerConfig?.runtime?.provider ??
          providerConfig?.default_profile?.provider ??
          providerConfig?.provider ??
          null,
        model:
          providerConfig?.runtime?.model ??
          providerConfig?.default_profile?.model ??
          providerConfig?.model ??
          null,
        sha256: providerConfigDigest,
      },
      migration_head: migration,
      velora_pack: {
        path: DEFAULT_VELORA_PACK,
        id: pack.id ?? null,
        version: pack.version ?? null,
        sha256: packDigest,
      },
    },
  };
  manifest.manifest_digest = sha256(Buffer.from(stableJson(manifest), "utf8"));
  return manifest;
}

function parseArgs(argv) {
  const options = {
    allowDirty: false,
    write: null,
    check: null,
    readinessReportId: process.env.HSM_RELEASE_READINESS_REPORT_ID ?? null,
  };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--allow-dirty") options.allowDirty = true;
    else if (arg === "--write") options.write = argv[++index] ?? fail("--write requires a path");
    else if (arg === "--check") options.check = argv[++index] ?? fail("--check requires a path");
    else if (arg === "--readiness-report-id")
      options.readinessReportId = argv[++index] ?? fail("--readiness-report-id requires a value");
    else if (arg === "--help") {
      console.log(
        "Usage: node scripts/company-os-release-digest.mjs [--write PATH | --check PATH] [--readiness-report-id ID] [--allow-dirty]",
      );
      process.exit(0);
    } else fail(`unknown argument: ${arg}`);
  }
  if (options.write && options.check) fail("--write and --check are mutually exclusive");
  return options;
}

export function main(argv = process.argv.slice(2)) {
  const options = parseArgs(argv);
  const manifest = buildReleaseManifest({
    allowDirty: options.allowDirty,
    readinessReportId: options.readinessReportId,
  });
  if (options.check) {
    const expected = JSON.parse(readFileSync(resolve(options.check), "utf8"));
    if (stableJson(expected) !== stableJson(manifest))
      fail(`release manifest mismatch: ${options.check}`);
  }
  const output = `${JSON.stringify(manifest, null, 2)}\n`;
  if (options.write) {
    const destination = resolve(options.write);
    const parent = resolve(destination, "..");
    if (!existsSync(parent)) fail(`manifest output directory is missing: ${parent}`);
    writeFileSync(destination, output, { encoding: "utf8", mode: 0o644 });
  }
  process.stdout.write(output);
}

if (import.meta.url === `file://${process.argv[1]}`) {
  try {
    main();
  } catch (error) {
    console.error(`release digest: ${error.message}`);
    process.exitCode = 1;
  }
}
