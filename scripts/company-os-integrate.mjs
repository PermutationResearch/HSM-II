#!/usr/bin/env node
// A local integration candidate is separate from both session edits and live DBs.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { basename, dirname, isAbsolute, join, relative, resolve } from "node:path";
import { pathToFileURL } from "node:url";

export function run(argv, { cwd, env = process.env, input, timeout = 120000 } = {}) {
  const result = spawnSync(argv[0], argv.slice(1), {
    cwd,
    env,
    input,
    encoding: "utf8",
    timeout,
    maxBuffer: 32 * 1024 * 1024,
  });
  if (result.error || result.status !== 0) {
    throw new Error(
      `${argv[0]} failed: ${result.error?.message ?? result.stderr ?? result.stdout}`,
    );
  }
  return result.stdout;
}
const git = (cwd, ...args) => run(["git", ...args], { cwd }).trim();
const sha = (bytes) => createHash("sha384").update(bytes).digest("hex");
const json = (value) => `${JSON.stringify(value, null, 2)}\n`;

export function migrations(dir) {
  if (!existsSync(dir)) throw new Error(`missing migrations directory: ${dir}`);
  const versions = new Set();
  return readdirSync(dir)
    .filter((name) => name.endsWith(".sql"))
    .map((name) => {
      const match = /^(\d+)__(.+)\.sql$/.exec(name);
      if (!match || BigInt(match[1]) > 9223372036854775807n)
        throw new Error(`invalid migration filename: ${name}`);
      const version = BigInt(match[1]).toString();
      if (versions.has(version)) throw new Error(`duplicate migration version: ${version}`);
      versions.add(version);
      const file = join(dir, name);
      if (!lstatSync(file).isFile()) throw new Error(`migration must be a regular file: ${name}`);
      const bytes = readFileSync(file);
      if (bytes.includes(0)) throw new Error(`NUL byte in migration: ${name}`);
      return { version, name, checksum: sha(bytes) };
    })
    .sort((a, b) => (BigInt(a.version) < BigInt(b.version) ? -1 : 1));
}

export function migrationDelta(baseline, candidate) {
  const byVersion = new Map(candidate.map((row) => [row.version, row]));
  for (const row of baseline) {
    const next = byVersion.get(row.version);
    if (!next || next.name !== row.name || next.checksum !== row.checksum) {
      throw new Error(
        `baseline migration ${row.name} was changed, deleted, or renamed; add a forward migration`,
      );
    }
  }
  const previous = new Set(baseline.map((row) => row.version));
  const added = candidate.filter((row) => !previous.has(row.version));
  const head = baseline.at(-1)?.version ?? "0";
  for (const row of added) {
    if (BigInt(row.version) <= BigInt(head))
      throw new Error(`new migration ${row.name} must be newer than baseline head ${head}`);
  }
  return added;
}

function commitRef(root, ref) {
  return git(root, "rev-parse", "--verify", "--end-of-options", `${ref}^{commit}`);
}
function sourceRoot() {
  return git(process.cwd(), "rev-parse", "--show-toplevel");
}
function doctor() {
  const root = sourceRoot();
  const status = run(["git", "status", "--porcelain=v1", "-uall", "-z"], { cwd: root })
    .split("\0")
    .filter(Boolean);
  // Rename records have an additional NUL-delimited source path.
  const entries = [];
  for (let i = 0; i < status.length; i++) {
    entries.push({ status: status[i].slice(0, 2), path: status[i].slice(3) });
    if (/[RC]/.test(status[i].slice(0, 2))) i++;
  }
  let published = null;
  try {
    published = commitRef(root, "origin/main");
  } catch {
    /* publication unknown */
  }
  const migrationRows = migrations(join(root, "migrations"));
  const changedMigrations = entries.filter((row) => row.path.startsWith("migrations/"));
  const differs = published
    ? git(root, "diff", "--name-only", published, "--", "migrations").split("\n").filter(Boolean)
    : [];
  return {
    schema: "hsm.integration_doctor.v1",
    root,
    head: commitRef(root, "HEAD"),
    changed_paths: entries.length,
    changed: entries,
    published_ref: published,
    publication_evidence: "local cached origin/main only; no fetch performed",
    database_checked: false,
    migrations: {
      count: migrationRows.length,
      head: migrationRows.at(-1)?.version ?? null,
      untracked: changedMigrations.filter((row) => row.status === "??").map((row) => row.path),
      changed: changedMigrations,
      differs_from_cached_main: differs,
    },
    next: "Commit each owned session change with its hooks; prepare an explicit base and ordered --pick commits. Do not migrate the shared database from a draft.",
  };
}

function prepare(options) {
  if (!options.base || !options.out)
    throw new Error("prepare requires --base REF and --out NEW_DIRECTORY");
  const source = realpathSync(sourceRoot());
  const requested = resolve(options.out);
  const out = join(realpathSync(dirname(requested)), basename(requested));
  const rel = relative(source, out);
  if (
    !isAbsolute(rel) &&
    rel !== ".." &&
    !rel.startsWith(`..${process.platform === "win32" ? "\\" : "/"}`)
  ) {
    throw new Error("candidate output must be outside the shared source checkout");
  }
  if (existsSync(out)) throw new Error(`candidate output already exists: ${out}`);
  const base = commitRef(source, options.base);
  const picks = options.picks.map((ref) => commitRef(source, ref));
  if (new Set(picks).size !== picks.length) throw new Error("duplicate --pick commits");
  for (const pick of picks) {
    if (git(source, "rev-list", "--parents", "-n", "1", pick).split(" ").length !== 2) {
      throw new Error(`--pick must name a single-parent commit: ${pick}`);
    }
  }
  mkdirSync(out, { mode: 0o700 });
  const checkout = join(out, "checkout");
  const manifest = {
    schema: "hsm.integration_candidate.v1",
    status: "preparing",
    source,
    base,
    picks,
  };
  const save = () => writeFileSync(join(out, "candidate.json"), json(manifest), { mode: 0o600 });
  save();
  try {
    run(["git", "clone", "--quiet", "--no-hardlinks", "--no-checkout", "--", source, checkout], {
      timeout: 600000,
    });
    git(checkout, "checkout", "--detach", base);
    const baseline = migrations(join(checkout, "migrations"));
    // No commits are created; the candidate remains staged for review and hooks.
    for (const pick of picks) git(checkout, "cherry-pick", "--no-commit", pick);
    const candidate = migrations(join(checkout, "migrations"));
    const added = migrationDelta(baseline, candidate);
    Object.assign(manifest, {
      status: "prepared",
      tree: git(checkout, "write-tree"),
      baseline,
      migrations: candidate,
      added_migrations: added.map((row) => row.name),
      changed_paths: git(checkout, "diff", "--cached", "--name-only", "-z")
        .split("\0")
        .filter(Boolean),
    });
    save();
    return { ...manifest, candidate_directory: out };
  } catch (error) {
    manifest.status = "blocked";
    manifest.error = error.message;
    save();
    throw new Error(
      `${error.message}\nCandidate preserved at ${out}. Fix the source commit and prepare a new directory.`,
    );
  }
}

export function assertCandidate(out, manifest) {
  if (manifest.schema !== "hsm.integration_candidate.v1" || manifest.status !== "prepared")
    throw new Error("candidate is not prepared");
  const checkout = join(out, "checkout");
  if (git(checkout, "rev-parse", "HEAD") !== manifest.base)
    throw new Error("candidate HEAD changed");
  git(checkout, "diff", "--quiet");
  if (git(checkout, "ls-files", "--others", "--exclude-standard"))
    throw new Error("candidate has untracked files");
  if (git(checkout, "write-tree") !== manifest.tree)
    throw new Error("candidate staged tree changed");
  if (json(migrations(join(checkout, "migrations"))) !== json(manifest.migrations))
    throw new Error("candidate migration bytes changed");
  migrationDelta(manifest.baseline, manifest.migrations);
  return checkout;
}

export function acceptanceChecks(options) {
  if (options.schemaOnly && options.checks)
    throw new Error("--schema-only and --checks are mutually exclusive");
  if (options.schemaOnly) return [];
  if (!options.checks)
    throw new Error(
      "full verification requires --checks JSON containing build and runtime acceptance checks; use --schema-only for schema evidence",
    );
  const checks = JSON.parse(readFileSync(resolve(options.checks), "utf8")).checks;
  if (
    !Array.isArray(checks) ||
    !checks.length ||
    checks.some(
      (row) =>
        !row.name ||
        !["build", "runtime"].includes(row.kind) ||
        !Array.isArray(row.argv) ||
        !row.argv.length ||
        row.argv.some((arg) => typeof arg !== "string" || !arg),
    )
  ) {
    throw new Error(
      "invalid acceptance checks: each needs name, kind (build/runtime), and an argv array",
    );
  }
  if (!["build", "runtime"].every((kind) => checks.some((row) => row.kind === kind)))
    throw new Error("full verification requires both build and runtime checks");
  if (
    checks.some(
      (row) =>
        row.timeout_ms !== undefined &&
        (!Number.isInteger(row.timeout_ms) || row.timeout_ms < 1000 || row.timeout_ms > 3600000),
    )
  ) {
    throw new Error("invalid acceptance timeout_ms: use an integer from 1000 to 3600000");
  }
  return checks;
}

async function verify(options) {
  if (!options.candidate) throw new Error("verify requires --candidate DIRECTORY");
  const out = resolve(options.candidate);
  const manifest = JSON.parse(readFileSync(join(out, "candidate.json"), "utf8"));
  let checkout;
  try {
    checkout = assertCandidate(out, manifest);
  } catch (error) {
    throw new Error(`candidate changed or has unstaged edits: ${error.message}`);
  }
  const checks = acceptanceChecks(options);
  const lock = join(out, "verification.lock");
  try {
    mkdirSync(lock, { mode: 0o700 });
  } catch (error) {
    if (error.code === "EEXIST")
      throw new Error(
        `verification is locked: ${lock}; wait for its owner, or inspect a stale lock before removing it`,
      );
    throw error;
  }
  const receipt = {
    schema: "hsm.integration_verification.v1",
    base: manifest.base,
    picks: manifest.picks,
    tree: manifest.tree,
    started_at: new Date().toISOString(),
    status: "running",
    checks,
    gates: [],
    production_promoted: false,
    upgrade_scope: "baseline schema replay; no operating data copied",
  };
  const receiptPath = join(out, "verification.json");
  const save = () => writeFileSync(receiptPath, json(receipt), { mode: 0o600 });
  try {
    writeFileSync(
      join(lock, "owner.json"),
      json({ pid: process.pid, started_at: receipt.started_at }),
      { mode: 0o600 },
    );
    save();
    const { verifyPostgres } = await import("./company-os-integration-postgres.mjs");
    await verifyPostgres({
      checkout,
      out,
      manifest,
      checks,
      gate: (entry) => {
        receipt.gates.push(entry);
        save();
      },
      assertUnchanged: () => assertCandidate(out, manifest),
    });
    assertCandidate(out, manifest);
    receipt.status = options.schemaOnly ? "schema_verified" : "integration_verified";
    receipt.finished_at = new Date().toISOString();
    save();
    return receipt;
  } catch (error) {
    receipt.status = "failed";
    receipt.error = error.message;
    receipt.finished_at = new Date().toISOString();
    save();
    throw new Error(`${error.message}\nVerification receipt: ${receiptPath}`);
  } finally {
    rmSync(lock, { recursive: true, force: true });
  }
}

// Verification happens on a staged tree. Only the final commit has a Bolt ID.
function releasePin(options) {
  if (!options.candidate) throw new Error("release-pin requires --candidate DIRECTORY");
  const out = resolve(options.candidate);
  const manifest = JSON.parse(readFileSync(join(out, "candidate.json"), "utf8"));
  const receipt = JSON.parse(readFileSync(join(out, "verification.json"), "utf8"));
  if (
    manifest.schema !== "hsm.integration_candidate.v1" ||
    manifest.status !== "prepared" ||
    receipt.schema !== "hsm.integration_verification.v1" ||
    receipt.status !== "integration_verified" ||
    receipt.base !== manifest.base ||
    receipt.tree !== manifest.tree ||
    !Array.isArray(manifest.picks) ||
    json(receipt.picks) !== json(manifest.picks)
  ) {
    throw new Error("release-pin requires a matching integration_verified receipt");
  }
  const checkout = join(out, "checkout");
  const commit = commitRef(checkout, "HEAD");
  if (git(checkout, "rev-parse", `${commit}^{tree}`) !== receipt.tree) {
    throw new Error("release commit tree differs from the verified tree");
  }
  const base = manifest.picks.length ? git(checkout, "show", "-s", "--format=%P", commit) : commit;
  if (base !== receipt.base)
    throw new Error("release commit or its parent differs from the verified base");
  const bolt = JSON.parse(
    run(["git-bolt", "check", commit, "--no-shallow", "--json"], {
      cwd: checkout,
      timeout: 600000,
    }),
  );
  if (
    bolt.profile !== "git-bolt-blake3-v1" ||
    !/^[a-f0-9]{64}$/.test(bolt.blake3) ||
    bolt.ancestry?.kind !== "complete_to_roots"
  ) {
    throw new Error("Git Bolt did not return a full-history BLAKE3 fingerprint");
  }
  return {
    schema: "hsm.release_pin.v1",
    commit,
    tree: receipt.tree,
    base: receipt.base,
    picks: receipt.picks,
    profile: bolt.profile,
    blake3: bolt.blake3,
    header_status: bolt.status,
    submodules: bolt.submodules,
  };
}

function parse(argv) {
  const [command, ...args] = argv;
  const options = { picks: [] };
  const names = {
    "--base": "base",
    "--out": "out",
    "--candidate": "candidate",
    "--checks": "checks",
  };
  for (let i = 0; i < args.length; i++) {
    if (args[i] === "--schema-only") options.schemaOnly = true;
    else if (args[i] === "--pick" || names[args[i]]) {
      const name = args[i];
      const value = args[++i];
      if (!value || value.startsWith("--")) throw new Error(`${name} needs a value`);
      if (name === "--pick") options.picks.push(value);
      else options[names[name]] = value;
    } else throw new Error(`unknown argument: ${args[i]}`);
  }
  const allowed = {
    doctor: [],
    prepare: ["base", "out", "picks"],
    verify: ["candidate", "checks", "schemaOnly"],
    "release-pin": ["candidate"],
  };
  if (allowed[command])
    for (const name of Object.keys(options)) {
      if (name === "picks" && !options.picks.length) continue;
      if (!allowed[command].includes(name)) throw new Error(`${command} does not accept ${name}`);
    }
  return { command, options };
}

export async function main(argv = process.argv.slice(2)) {
  if (!argv.length || argv[0] === "--help") {
    console.log(`Usage:
  node scripts/company-os-integrate.mjs doctor
  node scripts/company-os-integrate.mjs prepare --base REF [--pick COMMIT ...] --out NEW_DIRECTORY
  node scripts/company-os-integrate.mjs verify --candidate DIRECTORY (--schema-only | --checks FILE)
  node scripts/company-os-integrate.mjs release-pin --candidate DIRECTORY
See docs/company-os/SESSION_INTEGRATION.md.`);
    return;
  }
  const { command, options } = parse(argv);
  switch (command) {
    case "doctor":
      return console.log(json(doctor()));
    case "prepare":
      return console.log(json(prepare(options)));
    case "verify":
      return console.log(json(await verify(options)));
    case "release-pin":
      return console.log(json(releasePin(options)));
    default:
      throw new Error(`unknown command: ${command}`);
  }
}
if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  main().catch((error) => {
    console.error(`integration: ${error.message}`);
    process.exitCode = 1;
  });
}
