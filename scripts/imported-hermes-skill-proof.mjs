#!/usr/bin/env node

import { createHash } from "node:crypto";
import { readdir, readFile, realpath, stat, writeFile, mkdir, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, relative, resolve, sep } from "node:path";
import process from "node:process";
import { runFunctionalFixture } from "./company-skill-functional-fixture-runner.mjs";

const ROOT = resolve(import.meta.dirname, "..");
const OFFLINE_ROOT = "tests/fixtures/hermes-mlops";
const IMPORT_ROOTS = [OFFLINE_ROOT, ".claude/skills/hermes-main", ".claude/skills/hermes-optional"];
const OUTPUT = "docs/company-os/proofs/hermes-imported-skills.v1.json";
const FUNCTIONAL_FIXTURES = "config/company-os-imported-skill-functional-fixtures.v1.json";
const MAX_FILE_BYTES = 2 * 1024 * 1024;
const VOLATILE_PROOF_KEYS = new Set(["started_at", "finished_at", "path", "sha256"]);

function normalizeRuntimeString(value) {
  return value
    .replace(/\/private\/tmp\/hsm-skill-fixture-[A-Za-z0-9]+/g, "${SANDBOX}")
    .replace(/\/Users\/[^\s"']+\/hyper-stigmergic-morphogenesisII/g, "${ROOT}")
    .replace(
      /\b\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2}Z?)\b/g,
      "<timestamp>",
    )
    .replace(
      /\b[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}\b/gi,
      "<uuid>",
    );
}

function stableProofValue(value, key = "") {
  if (VOLATILE_PROOF_KEYS.has(key)) return undefined;
  if (typeof value === "string") return normalizeRuntimeString(value);
  if (Array.isArray(value)) return value.map((item) => stableProofValue(item));
  if (value && typeof value === "object") {
    const stable = {};
    for (const [childKey, childValue] of Object.entries(value)) {
      if (
        childKey === "sha256" &&
        (value.content_basis === "portable-migration-v1" ||
          value.path === "fixture.png" ||
          value.uri === "${SANDBOX}/fixture.png")
      ) {
        stable.sha256 = childValue;
        continue;
      }
      if (childKey === "environment") {
        stable.environment = {
          runner: childValue.runner,
        };
        continue;
      }
      const projected = stableProofValue(childValue, childKey);
      if (projected !== undefined) stable[childKey] = projected;
    }
    return stable;
  }
  return value;
}

function stableProof(report) {
  return stableProofValue(report);
}

async function walk(directory) {
  const files = [];
  for (const entry of await readdir(directory, { withFileTypes: true })) {
    const path = join(directory, entry.name);
    if (entry.isSymbolicLink())
      throw new Error(`import contains a symbolic link: ${relative(ROOT, path)}`);
    if (entry.isDirectory()) files.push(...(await walk(path)));
    else if (entry.isFile()) files.push(path);
  }
  return files;
}

function frontmatter(markdown) {
  const match = /^---\r?\n([\s\S]*?)\r?\n---(?:\r?\n|$)/.exec(markdown);
  if (!match) return { values: {}, body: markdown, error: "missing YAML frontmatter" };
  const values = {};
  for (const line of match[1].split(/\r?\n/)) {
    const field = /^([A-Za-z][A-Za-z0-9_-]*):\s*(.*?)\s*$/.exec(line);
    if (field && !field[2].startsWith("[") && !field[2].startsWith("{"))
      values[field[1]] = field[2].replace(/^['"]|['"]$/g, "");
  }
  return { values, body: markdown.slice(match[0].length), error: null };
}

function hash(parts) {
  const digest = createHash("sha256");
  for (const [path, bytes] of parts) {
    digest.update(path);
    digest.update("\0");
    digest.update(bytes);
    digest.update("\0");
  }
  return `sha256:${digest.digest("hex")}`;
}

function activateImportedSkill({ parsed, files }) {
  const headings = [...parsed.body.matchAll(/^#{1,6}\s+(.+?)\s*$/gm)].map((match) =>
    match[1].trim(),
  );
  const localResources = files
    .map(([path]) => path)
    .filter((path) => path !== "SKILL.md" && !/^scripts?\//i.test(path));
  const activation = {
    fixture_id: "hsm.imported_skill.activation.v1",
    verdict:
      parsed.values.name?.trim() && parsed.values.description?.trim() && parsed.body.trim()
        ? "pass"
        : "fail",
    checks: [
      "frontmatter_projection",
      "instruction_heading_index",
      "resource_inventory",
      "bounded_content_hash",
    ],
    projection: {
      name: parsed.values.name?.trim() ?? "",
      description: parsed.values.description?.trim() ?? "",
      instruction_heading_count: headings.length,
      local_resource_count: localResources.length,
      body_bytes: Buffer.byteLength(parsed.body, "utf8"),
    },
  };
  return activation;
}

async function proveSkill(skillFile, importRoot, fixtureManifest) {
  const skillDirectory = dirname(skillFile);
  const logicalPath = relative(ROOT, skillDirectory).split(sep).join("/");
  const rootReal = await realpath(resolve(ROOT, importRoot));
  const directoryReal = await realpath(skillDirectory);
  const contained = directoryReal === rootReal || directoryReal.startsWith(`${rootReal}${sep}`);
  const files = (await walk(skillDirectory)).sort();
  const parts = [];
  const violations = [];
  for (const file of files) {
    const info = await stat(file);
    const filePath = relative(skillDirectory, file).split(sep).join("/");
    if (info.size > MAX_FILE_BYTES) violations.push(`${filePath} exceeds ${MAX_FILE_BYTES} bytes`);
    if (importRoot === OFFLINE_ROOT && filePath === "SKILL.md")
      throw new Error("Offline packages must contain only fixture data");
    parts.push([file === skillFile ? "SKILL.md" : filePath, await readFile(file)]);
  }
  const markdown = (parts.find(([path]) => path === "SKILL.md")?.[1] ?? Buffer.alloc(0)).toString(
    "utf8",
  );
  const parsed = frontmatter(markdown);
  if (parsed.error) violations.push(parsed.error);
  if (!parsed.values.name?.trim()) violations.push("frontmatter.name is required");
  if (!parsed.values.description?.trim()) violations.push("frontmatter.description is required");
  if (!parsed.body.trim()) violations.push("skill body is empty");
  if (!contained) violations.push("skill directory escapes import root");
  const fixtures = parts
    .map(([path]) => path)
    .filter((path) => /(^|\/)(tests?|evals?|fixtures?)(\/|$)|\.(test|spec)\.[^.]+$/i.test(path));
  const scripts = parts
    .map(([path]) => path)
    .filter((path) => /(^|\/)(scripts?|bin)\//i.test(path) || /\.(py|sh|mjs|js|ts)$/i.test(path));
  const activation = activateImportedSkill({ parsed, files: parts });
  const fixture = fixtureManifest.get(parsed.values.name || logicalPath.split("/").at(-1));
  let functionalFixture;
  if (!fixture) {
    functionalFixture = {
      fixture_id: null,
      status: "missing",
      reason: "no explicit skill-owned functional fixture is registered",
    };
  } else {
    const run = (directory) =>
      runFunctionalFixture({
        skill: { directory, import_path: logicalPath },
        fixture,
      });
    if (importRoot === OFFLINE_ROOT) {
      if (!fixture.artifact_contract || fixture.commands?.length)
        throw new Error(`Offline reference must be inspected as data only: ${logicalPath}`);
      // Materialize the original inventory only for the duration of the artifact check.
      const directory = await mkdtemp(join(tmpdir(), "hermes-package-"));
      try {
        for (const [name, bytes] of parts) {
          const target = join(directory, name);
          await mkdir(dirname(target), { recursive: true });
          await writeFile(target, bytes, { flag: "wx" });
        }
        functionalFixture = await run(directory);
      } finally {
        await rm(directory, { recursive: true, force: true });
      }
    } else {
      functionalFixture = await run(skillDirectory);
    }
  }
  const functionalBlocker =
    functionalFixture.status === "pass"
      ? "canonical Company Skill promotion evidence absent"
      : functionalFixture.status === "blocked"
        ? "functional fixture was blocked by a missing external prerequisite or permission"
        : functionalFixture.status === "missing"
          ? "no explicit skill-owned functional fixture"
          : "functional fixture oracle failed";
  return {
    skill_id: parsed.values.name || logicalPath.split("/").at(-1),
    import_path: logicalPath,
    source_family:
      importRoot === OFFLINE_ROOT
        ? "offline_fixture"
        : importRoot.includes("optional")
          ? "hermes_optional"
          : "hermes_main",
    source_hash: hash(parts),
    structural_fixture: {
      fixture_id: "hsm.imported_skill.structure.v1",
      verdict: violations.length === 0 ? "pass" : "fail",
      checks: [
        "frontmatter",
        "non_empty_body",
        "path_confinement",
        "no_symlinks",
        "bounded_files",
        "content_hash",
      ],
      violations,
    },
    runtime_load_fixture: activation,
    executable_fixture: functionalFixture.status,
    fixture_files: fixtures,
    script_files: scripts,
    functional_fixture: functionalFixture,
    promotion_eligible: false,
    blockers: [functionalBlocker, "canonical Company Skill promotion evidence absent"],
  };
}

export async function buildReport() {
  const fixtureConfig = JSON.parse(await readFile(resolve(ROOT, FUNCTIONAL_FIXTURES), "utf8"));
  const fixtureManifest = new Map(
    (fixtureConfig.fixtures ?? []).map((fixture) => [fixture.skill_id, fixture]),
  );
  if (fixtureManifest.size !== fixtureConfig.fixtures.length)
    throw new Error("Duplicate fixture skill_id");
  const skills = [];
  for (const importRoot of IMPORT_ROOTS) {
    const absoluteRoot = resolve(ROOT, importRoot);
    const entry = importRoot === OFFLINE_ROOT ? "SKILL.md.fixture" : "SKILL.md";
    for (const file of await walk(absoluteRoot)) {
      if (file.endsWith(`${sep}${entry}`))
        skills.push(await proveSkill(file, importRoot, fixtureManifest));
    }
  }
  const seen = new Set();
  for (const skill of skills) {
    if (seen.has(skill.skill_id)) throw new Error(`Duplicate imported skill: ${skill.skill_id}`);
    seen.add(skill.skill_id);
  }
  for (const id of fixtureManifest.keys()) {
    if (!seen.has(id)) throw new Error(`Missing imported package for fixture: ${id}`);
  }
  skills.sort((a, b) => a.import_path.localeCompare(b.import_path));
  const passing = skills.filter((skill) => skill.structural_fixture.verdict === "pass").length;
  return {
    schema: "hsm.imported_skill_proof.v1",
    scope: IMPORT_ROOTS,
    proof_level: "structural_runtime_load_and_explicit_functional_fixtures",
    claim_boundary:
      "Each listed package has an offline fixture. The six offline_fixture packages are reference data only and are not installed skills. Executable packages exercise safe local paths; documentation-first packages validate an exact imported artifact contract and documented anchor. It does not prove credentialed external side effects, live transport delivery, or runtime promotion.",
    summary: {
      discovered: skills.length,
      structural_pass: passing,
      structural_fail: skills.length - passing,
      runtime_load_fixture_pass: skills.filter(
        (skill) => skill.runtime_load_fixture.verdict === "pass",
      ).length,
      functional_fixture_total: skills.length,
      functional_fixture_declared: skills.filter(
        (skill) => skill.functional_fixture.status !== "missing",
      ).length,
      functional_fixture_pass: skills.filter((skill) => skill.functional_fixture.status === "pass")
        .length,
      functional_fixture_blocked: skills.filter(
        (skill) => skill.functional_fixture.status === "blocked",
      ).length,
      functional_fixture_fail: skills.filter((skill) => skill.functional_fixture.status === "fail")
        .length,
      functional_fixture_missing: skills.filter(
        (skill) => skill.functional_fixture.status === "missing",
      ).length,
      promoted: 0,
    },
    skills,
  };
}

async function main() {
  const report = await buildReport();
  const encoded = `${JSON.stringify(report, null, 2)}\n`;
  const outputPath = resolve(ROOT, OUTPUT);
  if (process.argv.includes("--check")) {
    const existing = JSON.parse(await readFile(outputPath, "utf8"));
    if (JSON.stringify(stableProof(existing)) !== JSON.stringify(stableProof(report))) {
      throw new Error(`${OUTPUT} is stale; regenerate it`);
    }
  } else {
    await mkdir(dirname(outputPath), { recursive: true });
    await writeFile(outputPath, encoded);
  }
  console.log(JSON.stringify(report.summary));
  if (
    report.summary.structural_fail > 0 ||
    report.summary.functional_fixture_pass !== report.summary.discovered
  )
    process.exitCode = 1;
}

if (import.meta.url === `file://${process.argv[1]}`)
  main().catch((error) => {
    console.error(error.message);
    process.exit(1);
  });
