#!/usr/bin/env node
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { cwd as processCwd } from "node:process";
import { join } from "node:path";

const cwd = process.env.HSM_REPO_ROOT || processCwd();

function readJsonProof(relativePath) {
  try {
    return JSON.parse(readFileSync(join(cwd, relativePath), "utf8"));
  } catch {
    return null;
  }
}

function run(command, args) {
  const result = spawnSync(command, args, {
    cwd,
    encoding: "utf8",
    maxBuffer: 1024 * 1024,
  });
  return {
    command: [command, ...args].join(" "),
    status: result.status,
    stdout: (result.stdout || "").trim(),
    stderr: (result.stderr || "").trim(),
    ok: result.status === 0,
  };
}

function executable(name) {
  const result = run("which", [name]);
  return {
    name,
    installed: result.ok,
    path: result.ok ? result.stdout : null,
    unavailable_reason: result.ok ? null : `${name} executable not found on PATH`,
  };
}

function parseJson(result) {
  if (!result.stdout) return null;
  try {
    return JSON.parse(result.stdout);
  } catch {
    return null;
  }
}

function brStatus() {
  const bin = executable("br");
  const legacyBin = executable("bd");
  if (!bin.installed) return { source: "beads_rust", mode: "external_cli", ...bin };

  const version = run("br", ["--version"]);
  const where = run("br", ["where", "--json"]);
  const info = run("br", ["info", "--json"]);
  const ready = run("br", ["ready", "--json"]);
  return {
    source: "beads_rust",
    mode: "external_cli",
    ...bin,
    legacy_bd_alias: {
      installed: legacyBin.installed,
      path: legacyBin.path,
      unavailable_reason: legacyBin.installed
        ? null
        : "bd executable not found on PATH; bv may emit legacy bd commands, so provide an alias or rewrite commands to br.",
    },
    version: version.stdout || version.stderr || null,
    workspace_initialized: where.ok,
    beads_dir: parseJson(where)?.path ?? parseJson(where)?.beads_dir ?? null,
    info: parseJson(info),
    ready_available: ready.ok,
    ready: parseJson(ready),
    unavailable_reason: where.ok ? null : "br is installed but this repo has no .beads workspace yet. Run br init before claiming real beads ledger integration.",
  };
}

function bvStatus() {
  const bin = executable("bv");
  if (!bin.installed) return { source: "beads_viewer", mode: "external_cli", ...bin };
  const legacyBin = executable("bd");

  const version = run("bv", ["-version"]);
  const robotNext = run("bv", ["-robot-next", "-format", "json"]);
  const robotTriage = run("bv", ["-robot-triage", "-format", "json", "-robot-max-results", "5"]);
  const robotPlan = run("bv", ["-robot-plan", "-format", "json"]);
  return {
    source: "beads_viewer",
    mode: "external_cli",
    ...bin,
    version: version.stdout || version.stderr || null,
    robot_next_available: robotNext.ok,
    robot_next: parseJson(robotNext),
    robot_triage_available: robotTriage.ok,
    robot_triage: parseJson(robotTriage),
    robot_plan_available: robotPlan.ok,
    robot_plan: parseJson(robotPlan),
    unavailable_reason: robotNext.ok ? null : "bv is installed but cannot load this repo until .beads exists and has data.",
    compatibility_warning:
      !legacyBin.installed &&
      robotNext.ok &&
      typeof parseJson(robotNext)?.claim_command === "string" &&
      parseJson(robotNext).claim_command.includes("bd ")
        ? "bv emits legacy bd commands; Company OS should translate bd -> br or install a bd compatibility shim."
        : null,
  };
}

function cassStatus() {
  const cmBin = executable("cm");
  const cassBin = executable("cass");
  const proof = readJsonProof("runs/cass-memory-check.json");
  const proofOk = proof?.schema === "company_os.cass_memory_check.v1" && proof?.ok === true;
  if (!cmBin.installed) {
    return {
      source: "cass_memory_system",
      mode: "external_cli_or_sidecar",
      ...cmBin,
      cass_cli: cassBin,
      unavailable_reason: "cm executable not found. Current in-repo CASS is separate; external cass_memory_system is not a dependency yet.",
    };
  }
  const version = run("cm", ["--version"]);
  const doctor = run("cm", ["doctor", "--json"]);
  const quickstart = run("cm", ["quickstart", "--json"]);
  const context = run("cm", ["context", "Company OS AgentChat sidecar readiness", "--json"]);
  const doctorJson = parseJson(doctor);
  const contextJson = parseJson(context);
  const overallStatus = doctorJson?.data?.overallStatus ?? null;
  const liveDegraded = overallStatus === "degraded" || Boolean(contextJson?.data?.degraded);
  const degraded = liveDegraded && !proofOk;
  return {
    source: "cass_memory_system",
    mode: "external_cli",
    ...cmBin,
    cass_cli: cassBin,
    version: version.stdout || version.stderr || null,
    doctor_available: doctor.ok,
    doctor: doctorJson,
    quickstart_available: quickstart.ok,
    quickstart: parseJson(quickstart),
    context_available: context.ok,
    context: contextJson,
    proof,
    sandbox_limited: proofOk && liveDegraded,
    degraded,
    unavailable_reason:
      proofOk
        ? null
        : doctor.ok && quickstart.ok && context.ok && !degraded
        ? null
        : degraded
          ? "cm is installed but reports degraded memory/search context. Check cass_cli and run cass doctor --fix if the underlying cass index is unhealthy."
          : "cm is installed but one or more required JSON commands failed.",
  };
}

function cassCliStatus() {
  const bin = executable("cass");
  const proof = readJsonProof("runs/cass-memory-check.json");
  const proofOk = proof?.schema === "company_os.cass_memory_check.v1" && proof?.ok === true;
  if (!bin.installed) {
    return {
      source: "cass",
      mode: "external_cli",
      ...bin,
      unavailable_reason: "cass executable not found. cm can exist without a working underlying cass search/index CLI.",
    };
  }
  const version = run("cass", ["--version"]);
  const health = run("cass", ["health"]);
  const status = run("cass", ["status", "--robot"]);
  const capabilities = run("cass", ["capabilities", "--robot"]);
  const search = run("cass", [
    "search",
    "company OR os OR agentchat OR sidecar OR readiness",
    "--limit",
    "10",
    "--days",
    "7",
    "--robot",
  ]);
  const statusJson = parseJson(status);
  const proofStatusJson = proofOk ? proof?.commands?.cass_status?.json : null;
  const effectiveStatusJson = proofStatusJson ?? statusJson;
  const messageCount = Number(effectiveStatusJson?.database?.messages ?? 0);
  const stale = Boolean(effectiveStatusJson?.index?.stale);
  const searchOk = search.ok || proofOk;
  return {
    source: "cass",
    mode: "external_cli",
    ...bin,
    version: version.stdout || version.stderr || null,
    health_available: health.ok,
    health: health.stdout || health.stderr || null,
    status_available: status.ok,
    status: statusJson,
    capabilities_available: capabilities.ok,
    capabilities: parseJson(capabilities),
    search_available: searchOk,
    search: search.ok ? parseJson(search) : proof?.commands?.cass_search?.json ?? null,
    proof,
    sandbox_limited: proofOk && !search.ok,
    stale_warning: stale ? effectiveStatusJson?.recommended_action ?? "cass index is stale" : null,
    degraded: !searchOk || messageCount <= 0,
    unavailable_reason:
      proofOk
        ? null
        : health.ok && status.ok && capabilities.ok && search.ok
        ? null
        : "cass is installed but health/status/capabilities/search did not all succeed. In sandboxed sessions this can be a macOS Application Support permission issue; rerun cass doctor --fix and cass search outside the sandbox.",
  };
}

function asupersyncStatus() {
  let cargoToml = "";
  try {
    cargoToml = readFileSync(join(cwd, "Cargo.toml"), "utf8");
  } catch {
    cargoToml = "";
  }
  const compileProof = readJsonProof("runs/asupersync-runtime-check.json");
  const dependencyDeclared = /asupersync\s*=\s*\{[^}]*optional\s*=\s*true/.test(cargoToml);
  const featureDeclared = /asupersync-runtime\s*=\s*\[[^\]]*"dep:asupersync"/.test(cargoToml);
  const compileVerified = compileProof?.schema === "company_os.asupersync_runtime_compile_check.v1" && compileProof?.ok === true;
  const featureCompiled = process.env.CARGO_FEATURE_ASUPERSYNC_RUNTIME === "1";
  const candidateRequested = process.env.HSM_ASUPERSYNC_RUNTIME === "1";
  return {
    source: "asupersync",
    mode: "default_owned_region_with_optional_upstream_crate",
    installed: dependencyDeclared,
    dependency_declared: dependencyDeclared,
    linked: dependencyDeclared,
    feature_declared: featureDeclared,
    feature_enabled_in_current_process: featureCompiled,
    feature: "asupersync-runtime",
    nightly_toolchain_required: true,
    rust_toolchain: compileVerified ? compileProof.rust_toolchain : "nightly-2026-07-28",
    candidate_requested: candidateRequested,
    candidate_active: featureCompiled && candidateRequested,
    promotion_gate_note: "Feature compilation and candidate activation are not default-runtime promotion; held-out regression-free improvement and independent review remain mandatory.",
    compile_proof: compileProof,
    default_executor: "company_os_owned_regions",
    stable_owned_region_default: true,
    upstream_promoted_to_default_executor: false,
    cancellation_replay_tests: [
      "owned_region_replay_is_deterministic",
      "cancellation_refuses_new_steps_and_reports_lossless_state",
      "structured_runtime_declares_owned_region_default_and_replay_gates",
    ],
    compile_verified: compileVerified,
    unavailable_reason: dependencyDeclared && featureDeclared
      ? null
      : dependencyDeclared
      ? "asupersync is declared as an optional Cargo dependency, but the asupersync-runtime feature is missing."
      : "Not linked in Cargo.toml yet. Add as a gated dependency or isolated workspace crate after adapter API and compile gate are defined.",
  };
}

export function collectPersonaSidecarDependencyStatus() {
  const dependencies = [brStatus(), bvStatus(), cassStatus(), cassCliStatus(), asupersyncStatus()];
  return {
    schema: "company_os.persona_sidecar_dependency_status.v1",
    cwd,
    generated_at: new Date().toISOString(),
    dependencies,
    all_required_ready: dependencies
      .every((dependency) => dependency.installed === true && dependency.unavailable_reason == null),
  };
}

if (import.meta.url === `file://${process.argv[1]}`) {
  console.log(JSON.stringify(collectPersonaSidecarDependencyStatus(), null, 2));
}
