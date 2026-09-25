#!/usr/bin/env node
/**
 * Run the Company OS APEX candidate as an external-adapter runner.
 *
 * The agent and grader remain in Harbor's task sandbox. This process owns only
 * the Company OS claim/progress/complete lifecycle and a local evidence bundle.
 */
import { createHash } from "node:crypto";
import { spawn } from "node:child_process";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { delimiter, dirname, isAbsolute, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const scriptDir = dirname(fileURLToPath(import.meta.url));
const root = resolve(scriptDir, "..");
const externalRunnerCli = join(scriptDir, "company-os-external-runner.mjs");
const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-8][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/iu;
const jobNamePattern = /^[A-Za-z0-9][A-Za-z0-9._-]{0,120}$/u;
const COMPANY_OS_AGENT = "scripts.company_os_harbor_codex:CompanyOSHostCodex";

function sha256File(path) {
  return createHash("sha256").update(readFileSync(path)).digest("hex");
}

function walkFiles(rootPath, predicate, found = []) {
  if (!existsSync(rootPath)) return found;
  for (const entry of readdirSync(rootPath, { withFileTypes: true })) {
    const path = join(rootPath, entry.name);
    if (entry.isSymbolicLink()) continue;
    if (entry.isDirectory()) walkFiles(path, predicate, found);
    else if (entry.isFile() && predicate(path)) found.push(path);
  }
  return found.sort();
}

function artifactEvidence(paths) {
  const seen = new Set();
  return paths.map((path) => ({
    path,
    bytes: statSync(path).size,
    sha256: `sha256:${sha256File(path)}`,
  })).filter((artifact) => {
    if (seen.has(artifact.sha256)) return false;
    seen.add(artifact.sha256);
    return true;
  });
}

function parseReward(value) {
  const candidates = [
    value?.verifier_result?.rewards?.reward,
    value?.verifier_result?.reward,
    value?.reward,
  ];
  const score = candidates.find((candidate) => typeof candidate === "number" && Number.isFinite(candidate));
  return score === undefined ? null : score;
}

function readJson(path) {
  try {
    return JSON.parse(readFileSync(path, "utf8"));
  } catch {
    return null;
  }
}

function trajectoryToolNames(trajectory) {
  if (!trajectory || !Array.isArray(trajectory.steps)) return [];
  return trajectory.steps.flatMap((step) => {
    if (!step || !Array.isArray(step.tool_calls)) return [];
    return step.tool_calls
      .map((call) => call?.function_name)
      .filter((name) => typeof name === "string");
  });
}

function inspectTrajectory(path) {
  const trajectory = readJson(path);
  if (!trajectory || typeof trajectory !== "object") {
    return { trajectory: null, tools: [], failures: ["ATIF trajectory is not valid JSON"] };
  }
  const failures = [];
  if (typeof trajectory.schema_version !== "string" || !trajectory.schema_version.startsWith("ATIF-")) {
    failures.push("ATIF trajectory is missing a recognized schema_version");
  }
  if (!Array.isArray(trajectory.steps) || trajectory.steps.length === 0) {
    failures.push("ATIF trajectory has no steps");
  }
  const tools = trajectoryToolNames(trajectory);
  if (!tools.some((name) => name === "tool_search" || name === "mcp__codex__tool_search")) {
    failures.push("trajectory never recorded a tool_search call");
  }
  if (!tools.some((name) => name.startsWith("mcp__world__"))) {
    failures.push("trajectory never recorded an mcp__world__ call");
  }
  const forbidden = tools.filter((name) => (
    name === "web_search"
    || name === "web_search_call"
    || name.startsWith("mcp__codex_apps__")
    || (name.startsWith("mcp__") && !name.startsWith("mcp__world__") && name !== "mcp__codex__tool_search")
  ));
  if (forbidden.length > 0) {
    failures.push(`trajectory recorded forbidden tools: ${[...new Set(forbidden)].join(", ")}`);
  }
  const preflight = trajectory.extra?.mcp_preflight;
  if (!preflight || preflight.status !== "passed" || typeof preflight.output !== "string") {
    failures.push("trajectory is missing a passed world MCP preflight");
  } else if (!preflight.output.includes("world")) {
    failures.push("world MCP preflight output does not mention world");
  }
  return { trajectory, tools, failures };
}

function inspectNativeTrajectory(path) {
  const native = readJson(path);
  if (!native || typeof native !== "object" || !Array.isArray(native.events)) {
    return "native trajectory is not a valid codex-exec-json document";
  }
  return null;
}

/** Build the exact, single-trial Company OS APEX invocation. */
export function buildHarborCommand({
  apexRoot,
  taskPath,
  model,
  jobName,
  agentImportPath = COMPANY_OS_AGENT,
  agentEnv = {},
  verifierEnv = {},
  overrideMemoryMb = null,
}) {
  const envArgs = Object.entries(agentEnv).flatMap(([name, value]) => [
    "--agent-env", `${name}=${value}`,
  ]);
  const verifierEnvArgs = Object.entries(verifierEnv).flatMap(([name, value]) => [
    "--verifier-env", `${name}=${value}`,
  ]);
  const memoryArgs = overrideMemoryMb === null || overrideMemoryMb === undefined
    ? []
    : ["--override-memory-mb", String(overrideMemoryMb)];
  return {
    command: "harbor",
    args: [
      "run",
      "-p", taskPath,
      "--yes",
      "--agent-import-path", agentImportPath,
      "-m", model,
      "--job-name", jobName,
      "--n-concurrent", "1",
      ...memoryArgs,
      ...envArgs,
      ...verifierEnvArgs,
    ],
    env: { PYTHONPATH: [root, apexRoot].join(delimiter) },
  };
}

function redactHarborPlan(plan, sensitiveVerifierEnvNames = new Set()) {
  const args = [...plan.args];
  for (let index = 0; index < args.length - 1; index += 1) {
    if (args[index] !== "--verifier-env") continue;
    const [name] = String(args[index + 1]).split("=", 1);
    if (sensitiveVerifierEnvNames.has(name)) args[index + 1] = `${name}=<redacted>`;
  }
  return { ...plan, args };
}

function parseMemoryOverride(value) {
  if (value === undefined || value === null || String(value).trim() === "") return null;
  const parsed = Number(String(value).trim());
  if (!Number.isInteger(parsed) || parsed < 1) {
    throw new Error("HARBOR_OVERRIDE_MEMORY_MB must be a positive integer");
  }
  return parsed;
}

/**
 * Treat a Harbor run as successful only when its grader reward is exactly 1,
 * the native (untruncated) and ATIF trajectories are present, and the ATIF
 * evidence proves the intended world-MCP-only tool path.
 */
export function summarizeHarborJob(jobPath, exitCode) {
  const native = walkFiles(jobPath, (path) => path.endsWith("/trajectory.native.json"));
  const atif = walkFiles(jobPath, (path) => path.endsWith("/trajectory.json"));
  const preflights = walkFiles(jobPath, (path) => path.endsWith("/mcp-preflight.txt"));
  const results = walkFiles(jobPath, (path) => path.endsWith("/result.json"));
  const gradeDetails = walkFiles(jobPath, (path) => path.endsWith("/grade_details.json"));
  const artifacts = {
    native_trajectories: artifactEvidence(native),
    atif_trajectories: artifactEvidence(atif),
    mcp_preflights: artifactEvidence(preflights),
    harbor_results: artifactEvidence(results),
    verifier_details: artifactEvidence(gradeDetails),
  };
  if (native.length === 0 || atif.length === 0) {
    return {
      status: "error",
      score: null,
      reason: "APEX job is missing a native or ATIF trajectory; refusing to lose execution evidence",
      artifacts,
    };
  }
  if (results.length === 0) {
    return {
      status: "error",
      score: null,
      reason: "APEX job is missing Harbor's verifier result",
      artifacts,
    };
  }
  if (gradeDetails.length > 0) {
    const details = readJson(gradeDetails[0]);
    const verifierResults = details?.verifier_results;
    if (!["completed", "success"].includes(details?.grading_run_status) || !Array.isArray(verifierResults) || verifierResults.length === 0) {
      return {
        status: "error",
        score: null,
        reason: "APEX verifier did not return a successful non-empty verifier_results list",
        artifacts,
        gates: { passed: false, failures: ["invalid or empty verifier result"] },
      };
    }
  }
  const nativeFailure = inspectNativeTrajectory(native[0]);
  if (nativeFailure) {
    return {
      status: "error",
      score: null,
      reason: nativeFailure,
      artifacts,
    };
  }
  const parsedResults = results.map((path) => ({ path, result: readJson(path) }));
  const rewardedResults = parsedResults.filter(({ result }) => parseReward(result) !== null);
  if (rewardedResults.length === 0) {
    return { status: "error", score: null, reason: "APEX verifier result has no numeric reward", artifacts };
  }
  if (rewardedResults.length > 1) {
    return {
      status: "error",
      score: null,
      reason: "APEX job has multiple numeric verifier results; refusing an ambiguous score",
      artifacts,
    };
  }
  const result = rewardedResults[0].result;
  const score = parseReward(result);
  if (score === null) {
    return { status: "error", score: null, reason: "APEX verifier result has no numeric reward", artifacts };
  }
  const atifInspection = inspectTrajectory(atif[0]);
  const gateFailures = atifInspection.failures;
  if (exitCode !== 0) {
    return {
      status: "error",
      score,
      reason: [`Harbor exited ${exitCode}`, ...gateFailures].join("; "),
      artifacts,
      gates: { passed: false, failures: gateFailures },
    };
  }
  if (score !== 1) {
    return {
      status: "error",
      score,
      reason: [`APEX verifier reward was ${score}`, ...gateFailures].join("; "),
      artifacts,
      gates: { passed: false, failures: gateFailures },
    };
  }
  if (gateFailures.length > 0) {
    return {
      status: "error",
      score,
      reason: gateFailures.join("; "),
      artifacts,
      gates: { passed: false, failures: gateFailures },
    };
  }
  return {
    status: "success",
    score,
    reason: "APEX verifier reward was 1 and the world-MCP trajectory gates passed",
    artifacts,
    gates: {
      passed: true,
      failures: [],
      tool_search: true,
      world_mcp: true,
      web_search: false,
      personal_connectors: false,
    },
  };
}

function usage(message) {
  if (message) console.error(message);
  console.error("usage: apex-external-runner --company-id UUID --run-id UUID --runner-id ID --apex-root PATH --task PATH --model provider/model --out PATH [--job-name NAME]");
  process.exit(64);
}

function parseOptions(argv) {
  const options = {};
  for (let index = 0; index < argv.length; index += 2) {
    const name = argv[index];
    const value = argv[index + 1];
    if (!name?.startsWith("--") || value === undefined || Object.hasOwn(options, name.slice(2))) {
      usage(`invalid argument near ${name ?? "end of input"}`);
    }
    options[name.slice(2)] = value;
  }
  for (const required of ["company-id", "run-id", "runner-id", "apex-root", "task", "model", "out"]) {
    if (!options[required]?.trim()) usage(`--${required} is required`);
  }
  if (!uuid.test(options["company-id"]) || !uuid.test(options["run-id"])) usage("--company-id and --run-id must be UUIDs");
  if (options["runner-id"].length > 128 || /[\0\r\n]/u.test(options["runner-id"])) usage("--runner-id must be a bounded single-line identifier");
  if (options["job-name"] && !jobNamePattern.test(options["job-name"])) usage("--job-name contains unsupported characters");
  return options;
}

function requireDirectory(path, label) {
  const resolved = resolve(path);
  const link = lstatSync(resolved);
  if (link.isSymbolicLink() || !statSync(resolved).isDirectory()) {
    throw new Error(`${label} must be a directory and not a symlink`);
  }
  return resolved;
}

function run(command, args, options = {}) {
  return new Promise((resolveRun, rejectRun) => {
    const child = spawn(command, args, options);
    let spawnError;
    child.on("error", (error) => { spawnError = error; });
    child.on("close", (code, signal) => {
      if (spawnError) rejectRun(spawnError);
      else resolveRun({ code: code ?? 1, signal });
    });
  });
}

async function callback(command, { companyId, runId, runnerId, payloadPath, extra = [] }) {
  const args = [command, "--company-id", companyId];
  if (command !== "reconcile") args.push("--run-id", runId, "--runner-id", runnerId);
  args.push(...extra);
  if (payloadPath) args.push("--payload-file", payloadPath);
  const result = await run(process.execPath, [externalRunnerCli, ...args], { stdio: "inherit" });
  if (result.code !== 0) throw new Error(`Company OS external runner ${command} exited ${result.code}`);
}

function readApexSource(apexRoot) {
  const path = join(apexRoot, "apex_loop_truncated_tools_agent", "manifest.json");
  if (!existsSync(path)) return { manifest_path: null, source_revision: null };
  try {
    const manifest = JSON.parse(readFileSync(path, "utf8"));
    return { manifest_path: path, source_revision: manifest.source_revision ?? null };
  } catch {
    return { manifest_path: path, source_revision: null };
  }
}

function readTaskSource(taskPath) {
  const path = join(taskPath, "task.toml");
  return {
    task_toml_path: existsSync(path) ? path : null,
    task_toml_sha256: existsSync(path) ? `sha256:${sha256File(path)}` : null,
  };
}

function writeJson(path, value) {
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, `${JSON.stringify(value, null, 2)}\n`);
}

async function main() {
  const options = parseOptions(process.argv.slice(2));
  const apexRoot = requireDirectory(options["apex-root"], "--apex-root");
  const taskPath = requireDirectory(options.task, "--task");
  if (!existsSync(join(apexRoot, "apex_loop_truncated_tools_agent", "apex_loop_truncated_tools_agent.py"))) {
    throw new Error("--apex-root does not contain the APEX reference-agent package");
  }
  const out = resolve(options.out);
  if (!isAbsolute(out) || out === resolve("/")) throw new Error("--out must resolve to a non-root directory");
  mkdirSync(out, { recursive: true });
  const jobName = options["job-name"] ?? `company-os-apex-${options["run-id"]}`;
  const jobPath = join(out, "jobs", jobName);
  const logPath = join(out, "harbor.log");
  const manifestPath = join(out, "apex-company-os-manifest.json");
  const payloadPath = join(out, "company-os-evidence.json");
  const context = {
    companyId: options["company-id"],
    runId: options["run-id"],
    runnerId: options["runner-id"],
  };
  const agentEnv = {};
  if (process.env.OPENAI_BASE_URL?.trim()) {
    agentEnv.OPENAI_BASE_URL = process.env.OPENAI_BASE_URL.trim();
  }
  if (process.env.CODEX_AUTH_JSON_PATH?.trim()) {
    agentEnv.CODEX_AUTH_JSON_PATH = process.env.CODEX_AUTH_JSON_PATH.trim();
  }
  if (!agentEnv.OPENAI_BASE_URL) {
    throw new Error("OPENAI_BASE_URL is required for the Company OS host model proxy");
  }
  if (options.model !== "gpt-5.6-luna") {
    throw new Error("the Company OS APEX lane is pinned to gpt-5.6-luna; use the reference command for another model");
  }
  if (!agentEnv.CODEX_AUTH_JSON_PATH && !process.env.OPENAI_API_KEY?.trim()) {
    throw new Error("set CODEX_AUTH_JSON_PATH to a private auth.json path (or provide OPENAI_API_KEY through a separately managed Harbor config)");
  }
  const plan = buildHarborCommand({
    apexRoot,
    taskPath,
    model: options.model,
    jobName,
    agentEnv,
    verifierEnv: (() => {
      const values = {};
      const verifierModel = process.env.HARBOR_VERIFIER_MODEL?.trim();
      const verifierBase = process.env.HARBOR_VERIFIER_API_BASE?.trim();
      const verifierKey = process.env.HARBOR_VERIFIER_API_KEY?.trim();
      const verifierKeyName = process.env.HARBOR_VERIFIER_API_KEY_NAME?.trim() || "PERPLEXITY_API_KEY";
      if (verifierModel) values.GRADING_MODEL = verifierModel;
      if (verifierBase) values.LITELLM_PROXY_API_BASE = verifierBase;
      if (verifierKey) values[verifierKeyName] = verifierKey;
      return values;
    })(),
    overrideMemoryMb: parseMemoryOverride(process.env.HARBOR_OVERRIDE_MEMORY_MB),
  });
  const verifierKeyName = process.env.HARBOR_VERIFIER_API_KEY_NAME?.trim() || "PERPLEXITY_API_KEY";
  const apexSource = readApexSource(apexRoot);
  if (!apexSource.source_revision) {
    throw new Error("--apex-root manifest.json has no source_revision; refusing an unpinned APEX run");
  }
  const startedAt = new Date().toISOString();
  let claimed = false;
  let harborExitCode = null;
  let outcome;

  try {
    await callback("claim", context);
    claimed = true;
    await callback("progress", { ...context, extra: ["--progress", "0.05", "--message", "APEX Harbor trial started."] });
    const logHandle = await import("node:fs").then(({ createWriteStream }) => createWriteStream(logPath, { flags: "a" }));
    const child = spawn(plan.command, plan.args, {
      cwd: out,
      env: { ...process.env, ...plan.env },
      stdio: ["ignore", "pipe", "pipe"],
    });
    child.stdout.pipe(logHandle, { end: false });
    child.stderr.pipe(logHandle, { end: false });
    const result = await new Promise((resolveChild, rejectChild) => {
      child.on("error", rejectChild);
      child.on("close", (code) => resolveChild(code ?? 1));
    });
    logHandle.end();
    harborExitCode = result;
    outcome = summarizeHarborJob(jobPath, result);
  } catch (error) {
    outcome = {
      status: "error",
      score: null,
      reason: error instanceof Error ? error.message : String(error),
      artifacts: {
        native_trajectories: [],
        atif_trajectories: [],
        mcp_preflights: [],
        harbor_results: [],
      },
    };
  }

  const manifest = {
    schema: "hsm.company_os.apex_external_runner.v1",
    started_at: startedAt,
    finished_at: new Date().toISOString(),
    company_os: {
      ...context,
      external_adapter: true,
      adapter: {
        import_path: COMPANY_OS_AGENT,
        codex_version: "0.155.0",
      },
    },
    apex: {
      source: apexSource,
      task: readTaskSource(taskPath),
      model: options.model,
      task_path: taskPath,
      job_name: jobName,
      canonical_limits: { max_steps: 100, timeout_sec: 10800, max_output_lines: 200, max_output_chars: 32768 },
    },
    harbor: {
      command: redactHarborPlan(plan, new Set([verifierKeyName])),
      job_path: jobPath,
      exit_code: harborExitCode,
      log: logPath,
    },
    outcome,
  };
  writeJson(manifestPath, manifest);
  const evidence = {
    schema: manifest.schema,
    manifest: { path: manifestPath, sha256: `sha256:${sha256File(manifestPath)}` },
    outcome: {
      status: outcome.status,
      score: outcome.score,
      reason: outcome.reason,
      gates: outcome.gates ?? null,
    },
    artifacts: outcome.artifacts,
  };
  writeJson(payloadPath, evidence);

  if (claimed) {
    try {
      await callback("progress", {
        ...context,
        payloadPath,
        extra: ["--progress", "0.95", "--message", "APEX Harbor trial finished; evidence bundle recorded."],
      });
      await callback("complete", {
        ...context,
        payloadPath,
        extra: ["--status", outcome.status, "--summary", outcome.reason],
      });
    } catch (error) {
      console.error(`Company OS callback failed after evidence was recorded: ${error instanceof Error ? error.message : String(error)}`);
      process.exitCode = 1;
      return;
    }
  }

  console.log(JSON.stringify({ status: outcome.status, score: outcome.score, manifest: manifestPath }));
  if (outcome.status !== "success") process.exitCode = 1;
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  main().catch((error) => {
    console.error(`APEX external runner failed: ${error instanceof Error ? error.message : String(error)}`);
    process.exitCode = 1;
  });
}
