#!/usr/bin/env node

import { createHash } from "node:crypto";
import { mkdir, mkdtemp, readdir, readFile, realpath, rm, stat, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, relative, resolve } from "node:path";
import { spawn } from "node:child_process";
import process from "node:process";

const ROOT = resolve(import.meta.dirname, "..");
const MAX_OUTPUT_BYTES = 64 * 1024;
const DEFAULT_TIMEOUT_MS = 30_000;
const BLOCKED_RE =
  /(not found|missing|required|credential|token|api key|permission|network|browser|install|module|dependency|authorization|auth)/i;

function sha256(bytes) {
  return `sha256:${createHash("sha256").update(bytes).digest("hex")}`;
}

function stableJson(value) {
  if (Array.isArray(value))
    return JSON.stringify(value.map((item) => JSON.parse(stableJson(item))));
  if (value && typeof value === "object") {
    const sorted = Object.fromEntries(
      Object.keys(value)
        .sort()
        .map((key) => [key, JSON.parse(stableJson(value[key]))]),
    );
    return JSON.stringify(sorted);
  }
  return JSON.stringify(value);
}

function normalizeRuntimeText(text, values) {
  return text
    .split(values.SKILL_DIR)
    .join("${SKILL_DIR}")
    .split(values.SANDBOX)
    .join("${SANDBOX}")
    .split(ROOT)
    .join("${ROOT}")
    .replace(
      /\b\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2}Z?)\b/g,
      "<timestamp>",
    )
    .replace(
      /\b[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}\b/gi,
      "<uuid>",
    );
}

function normalizeRuntimeValue(value, values) {
  if (typeof value === "string") return normalizeRuntimeText(value, values);
  if (Array.isArray(value)) return value.map((item) => normalizeRuntimeValue(item, values));
  if (value && typeof value === "object") {
    return Object.fromEntries(
      Object.entries(value).map(([key, item]) => [key, normalizeRuntimeValue(item, values)]),
    );
  }
  return value;
}

function isEphemeralFixturePath(path) {
  const normalized = path.split("\\").join("/");
  return (
    normalized.split("/").includes("pycache") ||
    normalized.split("/").includes("__pycache__") ||
    normalized.endsWith(".pyc")
  );
}

function substitute(value, values) {
  if (typeof value === "string") {
    return value.replace(/\$\{([A-Z_]+)\}/g, (_, key) => values[key] ?? `\${${key}}`);
  }
  if (Array.isArray(value)) return value.map((item) => substitute(item, values));
  if (value && typeof value === "object") {
    return Object.fromEntries(
      Object.entries(value).map(([key, item]) => [key, substitute(item, values)]),
    );
  }
  return value;
}

// OpenClaw displays only the first 42 characters of each absolute path.
// Match the actual rendered cells before replacing the private temporary root.
function fixtureStdout(text, values, fixture) {
  if (fixture.skill_id === "openclaw-migration") {
    for (const [label, name] of [
      ["Source", "openclaw"],
      ["Target", "hermes"],
    ]) {
      const cell = [...join(values.SANDBOX, name)].slice(0, 42).join("").padEnd(42);
      text = text.replace(
        label + ":  " + cell + "  ║",
        label + ":  " + values.SANDBOX + "/" + name + "  ║",
      );
    }
  }
  return normalizeRuntimeText(text, values);
}

function fileEvidence(sandbox, path, bytes, fixture) {
  const name = relative(sandbox, path);
  if (
    fixture?.skill_id !== "openclaw-migration" ||
    (name !== "migration-report/report.json" && name !== "migration-report/summary.md")
  )
    return { bytes: bytes.length, sha256: sha256(bytes) };
  // The two generated reports embed a run timestamp and the absolute sandbox.
  // Assertions below still inspect the original bytes.
  const text = bytes
    .toString("utf8")
    .split(sandbox)
    .join("${SANDBOX}")
    .replace(/("timestamp": "|^- Timestamp: )\d{8}T\d{6}/gm, "$1<timestamp>");
  return {
    content_basis: "portable-migration-v1",
    bytes: Buffer.byteLength(text),
    sha256: sha256(text),
  };
}

async function walkFiles(directory, fixture, prefix = directory) {
  const files = [];
  let entries;
  try {
    entries = await readdir(directory, { withFileTypes: true });
  } catch {
    return files;
  }
  for (const entry of entries) {
    const path = join(directory, entry.name);
    if (entry.isSymbolicLink()) continue;
    if (entry.isDirectory() && (entry.name === "pycache" || entry.name === "__pycache__")) continue;
    if (entry.isDirectory()) files.push(...(await walkFiles(path, fixture, prefix)));
    else if (entry.isFile() && !isEphemeralFixturePath(path)) {
      const bytes = await readFile(path);
      files.push({
        path: relative(prefix, path).split("\\").join("/"),
        ...fileEvidence(prefix, path, bytes, fixture),
      });
    }
  }
  return files.sort((a, b) => a.path.localeCompare(b.path));
}

async function seedFiles(sandbox, entries = []) {
  for (const entry of entries) {
    const path = resolve(sandbox, entry.path);
    if (path !== sandbox && !path.startsWith(`${sandbox}/`))
      throw new Error(`fixture seed escapes sandbox: ${entry.path}`);
    await mkdir(resolve(path, ".."), { recursive: true });
    await writeFile(path, entry.body ?? "", "utf8");
  }
}

function parseJson(stdout) {
  const text = stdout.trim();
  if (!text) return null;
  try {
    return JSON.parse(text);
  } catch {
    return null;
  }
}

function readPath(value, path) {
  return path.split(".").reduce((current, key) => current && current[key], value);
}

function jsonAssertions(actual, expected) {
  if (!expected) return [];
  const failures = [];
  for (const [path, value] of Object.entries(expected)) {
    if (JSON.stringify(readPath(actual, path)) !== JSON.stringify(value)) {
      failures.push(
        `JSON ${path} expected ${JSON.stringify(value)} got ${JSON.stringify(readPath(actual, path))}`,
      );
    }
  }
  return failures;
}

function isInside(root, candidate) {
  return candidate === root || candidate.startsWith(`${root}/`);
}

async function runArtifactContract({ skill, fixture, sandbox, values }) {
  const contract = substitute(fixture.artifact_contract ?? {}, values);
  const skillRoot = resolve(skill.directory);
  const expectedFiles = [
    ...new Set(
      (contract.required_files ?? ["SKILL.md"]).map((path) => String(path).split("\\").join("/")),
    ),
  ].sort();
  const actualFiles = (await walkFiles(skillRoot)).map((file) => file.path).sort();
  const failures = [];
  const expectedSet = new Set(expectedFiles);
  const actualSet = new Set(actualFiles);

  if (contract.frontmatter_name || contract.require_non_empty_body) {
    const skillMarkdownPath = resolve(skillRoot, "SKILL.md");
    try {
      const markdown = await readFile(skillMarkdownPath, "utf8");
      const frontmatter = /^---\r?\n([\s\S]*?)\r?\n---(?:\r?\n|$)/.exec(markdown);
      const name = frontmatter?.[1].match(/^name:\s*(.*?)\s*$/m)?.[1]?.replace(/^['"]|['"]$/g, "");
      const body = frontmatter ? markdown.slice(frontmatter[0].length) : "";
      if (contract.frontmatter_name && name !== contract.frontmatter_name) {
        failures.push(
          `contract frontmatter.name expected ${JSON.stringify(contract.frontmatter_name)} got ${JSON.stringify(name)}`,
        );
      }
      if (contract.require_non_empty_body && !body.trim()) {
        failures.push("contract SKILL.md body is empty");
      }
    } catch (error) {
      failures.push(`contract SKILL.md metadata unreadable (${error.message})`);
    }
  }

  for (const path of expectedFiles) {
    if (!actualSet.has(path)) failures.push(`contract file missing: ${path}`);
  }
  if (contract.exact_inventory !== false) {
    for (const path of actualFiles) {
      if (!expectedSet.has(path)) failures.push(`contract file not registered: ${path}`);
    }
  }

  const checkedFiles = [];
  for (const relativePath of expectedFiles) {
    const path = resolve(skillRoot, relativePath);
    if (!isInside(skillRoot, path)) {
      failures.push(`contract path escapes skill directory: ${relativePath}`);
      continue;
    }
    try {
      const info = await stat(path);
      if (!info.isFile()) throw new Error("not a file");
      const bytes = await readFile(path);
      checkedFiles.push({ path: relativePath, bytes: bytes.length, sha256: sha256(bytes) });
      for (const expected of contract.content_contains?.[relativePath] ?? []) {
        if (!bytes.toString("utf8").includes(expected)) {
          failures.push(`contract ${relativePath} missing ${JSON.stringify(expected)}`);
        }
      }
    } catch (error) {
      failures.push(`contract file unreadable: ${relativePath} (${error.message})`);
    }
  }

  const report = {
    schema: "hsm.skill_artifact_contract.v1",
    fixture_id: fixture.fixture_id,
    skill_id: fixture.skill_id,
    import_path: skill.import_path,
    exact_inventory: contract.exact_inventory !== false,
    expected_files: expectedFiles,
    actual_files: actualFiles,
    checked_files: checkedFiles,
    passed: failures.length === 0,
    failures,
  };
  const output = contract.output ?? "skill-artifact-contract.json";
  const outputPath = resolve(sandbox, output);
  if (!isInside(sandbox, outputPath)) throw new Error(`contract output escapes sandbox: ${output}`);
  await mkdir(resolve(outputPath, ".."), { recursive: true });
  await writeFile(outputPath, `${JSON.stringify(report, null, 2)}\n`, "utf8");

  return {
    command: normalizeRuntimeValue(["artifact-contract", skill.import_path], values),
    exit_code: failures.length === 0 ? 0 : 1,
    signal: null,
    timed_out: false,
    stdout: normalizeRuntimeText(
      `${JSON.stringify({ fixture_id: fixture.fixture_id, passed: report.passed })}\n`,
      values,
    ),
    stderr: "",
    parsed_json: normalizeRuntimeValue(report, values),
    oracle_failures: normalizeRuntimeValue(failures, values),
  };
}

function runCommand(command, cwd, env, timeoutMs = DEFAULT_TIMEOUT_MS) {
  return new Promise((resolveResult) => {
    const child = spawn(command.command, command.args, {
      cwd,
      env,
      shell: false,
      stdio: ["ignore", "pipe", "pipe"],
    });
    let stdout = "";
    let stderr = "";
    let timedOut = false;
    const append = (current, chunk) => {
      const next = current + chunk.toString("utf8");
      return next.length > MAX_OUTPUT_BYTES
        ? `${next.slice(0, MAX_OUTPUT_BYTES)}\n[truncated]`
        : next;
    };
    child.stdout.on("data", (chunk) => {
      stdout = append(stdout, chunk);
    });
    child.stderr.on("data", (chunk) => {
      stderr = append(stderr, chunk);
    });
    const timer = setTimeout(() => {
      timedOut = true;
      child.kill("SIGTERM");
    }, timeoutMs);
    child.on("error", (error) => {
      clearTimeout(timer);
      resolveResult({
        exit_code: null,
        signal: null,
        timed_out: timedOut,
        stdout,
        stderr: `${stderr}${error.message}`,
      });
    });
    child.on("close", (code, signal) => {
      clearTimeout(timer);
      resolveResult({ exit_code: code, signal, timed_out: timedOut, stdout, stderr });
    });
  });
}

async function fixtureEnvironment(env) {
  let python = null;
  const result = await runCommand({ command: "python3", args: ["--version"] }, ROOT, env, 5_000);
  python = (result.stdout || result.stderr).trim().split(/\s+/).at(-1) ?? null;
  return {
    node: process.version,
    python,
    platform: process.platform,
    arch: process.arch,
    runner: "hsm.company_skill_functional_fixture_runner.v1",
  };
}

export async function runFunctionalFixture({ skill, fixture }) {
  const sandbox = await mkdtemp(join(await realpath(tmpdir()), "hsm-skill-fixture-"));
  const values = { ROOT, SKILL_DIR: skill.directory, SANDBOX: sandbox };
  const started = new Date().toISOString();
  const fixtureHash = sha256(Buffer.from(stableJson(fixture), "utf8"));
  // Offline fixtures must not inherit host credentials or read the operator's personal skills.
  const baseEnv = {
    PATH: process.env.PATH,
    HOME: join(sandbox, "home"),
    TMPDIR: sandbox,
  };
  await mkdir(baseEnv.HOME);
  const env = {
    ...baseEnv,
    ...substitute(fixture.env ?? {}, values),
    HSM_SKILL_FIXTURE: fixture.fixture_id,
    PYTHONPYCACHEPREFIX: join(sandbox, "pycache"),
  };
  await seedFiles(sandbox, substitute(fixture.seed_files ?? [], values));
  const before = await walkFiles(sandbox, fixture);
  const commands = [];
  const oracleFailures = [];
  let blocked = false;
  if (fixture.artifact_contract) {
    const contract = await runArtifactContract({ skill, fixture, sandbox, values });
    commands.push(contract);
    oracleFailures.push(
      ...contract.oracle_failures.map((failure) => `artifact-contract: ${failure}`),
    );
  }
  for (const raw of fixture.commands ?? []) {
    const command = substitute(raw, values);
    const result = await runCommand(
      command,
      sandbox,
      env,
      command.timeout_ms ?? DEFAULT_TIMEOUT_MS,
    );
    const parsed = parseJson(result.stdout);
    const failures = [];
    if (result.exit_code !== 0 || result.signal || result.timed_out) {
      const reason = `${result.stderr}\n${result.stdout}`;
      if (result.exit_code === null || BLOCKED_RE.test(reason)) blocked = true;
      failures.push(`command exited ${result.exit_code ?? "unstarted"}`);
    }
    failures.push(...jsonAssertions(parsed, command.expect_json));
    for (const expected of command.stdout_contains ?? [])
      if (!result.stdout.includes(expected))
        failures.push(`stdout missing ${JSON.stringify(expected)}`);
    commands.push({
      command: normalizeRuntimeValue([command.command, ...(command.args ?? [])], values),
      exit_code: result.exit_code,
      signal: result.signal,
      timed_out: result.timed_out,
      stdout: fixtureStdout(result.stdout, values, fixture),
      stderr: normalizeRuntimeText(result.stderr, values),
      parsed_json: normalizeRuntimeValue(parsed, values),
      oracle_failures: normalizeRuntimeValue(failures, values),
    });
    oracleFailures.push(...failures.map((failure) => `${command.command}: ${failure}`));
    if (failures.length && blocked) break;
  }
  const combinedStdout = commands.map((command) => command.stdout).join("\n");
  for (const expected of fixture.stdout_contains ?? []) {
    if (!combinedStdout.includes(expected)) {
      oracleFailures.push(`combined stdout missing ${JSON.stringify(expected)}`);
    }
  }
  const after = await walkFiles(sandbox, fixture);
  const beforeMap = new Map(before.map((file) => [file.path, file]));
  const afterMap = new Map(after.map((file) => [file.path, file]));
  const filesystemDiff = {
    added: after.filter((file) => !beforeMap.has(file.path)),
    changed: after.filter(
      (file) => beforeMap.has(file.path) && beforeMap.get(file.path).sha256 !== file.sha256,
    ),
    removed: before.filter((file) => !afterMap.has(file.path)),
  };
  const artifacts = [];
  for (const rawPath of fixture.required_artifacts ?? []) {
    const path = substitute(rawPath, values);
    try {
      const info = await stat(path);
      if (!info.isFile()) throw new Error("not a file");
      const bytes = await readFile(path);
      artifacts.push({
        uri: normalizeRuntimeText(path, values).replace("${ROOT}/", ""),
        path: normalizeRuntimeText(path, values),
        ...fileEvidence(sandbox, path, bytes, fixture),
        present: true,
      });
      for (const expected of fixture.artifact_contains?.[rawPath] ?? []) {
        if (!bytes.toString("utf8").includes(expected))
          oracleFailures.push(`artifact ${rawPath} missing ${JSON.stringify(expected)}`);
      }
    } catch (error) {
      artifacts.push({
        uri: normalizeRuntimeText(path, values),
        path: normalizeRuntimeText(path, values),
        present: false,
        error: normalizeRuntimeText(error.message, values),
      });
      oracleFailures.push(`required artifact missing: ${rawPath}`);
    }
  }
  const status = blocked ? "blocked" : oracleFailures.length ? "fail" : "pass";
  const report = {
    fixture_id: fixture.fixture_id,
    fixture_hash: fixtureHash,
    status,
    started_at: started,
    finished_at: new Date().toISOString(),
    environment: await fixtureEnvironment(baseEnv),
    tool_calls: commands.map(({ command, exit_code, signal, timed_out }) => ({
      command,
      exit_code,
      signal,
      timed_out,
    })),
    commands,
    filesystem_diff: filesystemDiff,
    artifacts,
    oracle: { passed: status === "pass", failures: oracleFailures },
    sandbox_disposable: true,
  };
  await rm(sandbox, { recursive: true, force: true });
  return report;
}
