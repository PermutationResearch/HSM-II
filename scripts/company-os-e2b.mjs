#!/usr/bin/env node
import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import { closeSync, mkdirSync, openSync, readFileSync, writeSync } from "node:fs";
import { join, resolve } from "node:path";
import { parseArgs, promisify } from "node:util";
import { pathToFileURL } from "node:url";

const execute = promisify(execFile);
const commandMs = 15_000;
const smoke = { case: 1, variant: "candidate", repeat: 1 };
const usage =
  "node scripts/company-os-e2b.mjs check | (local|smoke|batch) --binary PATH --output DIR";

function* matrix() {
  for (let n = 1; n <= 10; n++) {
    for (let repeat = 1; repeat <= 5; repeat++) {
      for (const variant of ["baseline", "candidate"]) yield { case: n, variant, repeat };
    }
  }
}

function remoteFailure(stage, err) {
  // SDK messages can contain command output and credential-bearing request data.
  const status = Number.isInteger(err.statusCode) ? " HTTP " + err.statusCode : "";
  return new Error("E2B " + stage + " failed" + status + " (" + err.name + ")");
}

async function runSandbox(Sandbox, image, args) {
  const path = "/home/user/company-os-regression-pilot";
  let sandbox;
  let stage = "provision";
  try {
    sandbox = await Sandbox.create("base", {
      timeoutMs: 60_000,
      lifecycle: { onTimeout: "kill" },
      requestTimeoutMs: 20_000,
      allowInternetAccess: false,
      network: { allowPublicTraffic: false, dnsServers: [] },
      metadata: { purpose: "company-os-regression" },
    });
    stage = "upload";
    await sandbox.files.write(path, image, { requestTimeoutMs: 20_000 });
    stage = "execution";
    // Only fixed paths and matrix values enter the remote shell.
    const command = [
      `chmod 700 ${path} && exec /usr/bin/unshare --user --map-current-user --net --keep-caps --`,
      `/bin/sh -ec 'ip link set lo up && exec "$@"' offline`,
      "env BLOOD_CALLS=off BLOOD_OFFLINE=1 BLOOD_TOOLCHAIN_AUTO=0 CARGO_NET_OFFLINE=true OTEL_SDK_DISABLED=true",
      path,
      ...args,
    ].join(" ");
    const { stdout, exitCode } = await sandbox.commands.run(command, { timeoutMs: commandMs });
    if (exitCode !== 0) throw new Error("Nonzero exit");
    return { stdout, sandbox_id: sandbox.sandboxId };
  } catch (err) {
    throw remoteFailure(stage, err);
  } finally {
    if (sandbox) {
      try {
        await sandbox.kill({ requestTimeoutMs: 15_000 });
      } catch (err) {
        throw remoteFailure("cleanup for " + sandbox.sandboxId, err);
      }
    }
  }
}

function requireSmoke(output, digest) {
  let row;
  try {
    row = JSON.parse(readFileSync(join(output, "smoke.jsonl"), "utf8"));
  } catch {
    throw new Error("Missing or invalid smoke.jsonl. Run smoke first.");
  }
  if (
    row?.mode !== "smoke" ||
    !row.sandbox_id ||
    row.binary_sha256 !== digest ||
    row.result?.passed !== true ||
    row.case !== smoke.case ||
    row.variant !== smoke.variant ||
    row.repeat !== smoke.repeat
  ) {
    throw new Error("Batch requires a passing E2B smoke for this binary.");
  }
}

export async function runPilot({ mode, binary, output }, Sandbox) {
  if (!["local", "smoke", "batch"].includes(mode) || !binary || !output) throw new Error(usage);
  const image = readFileSync(binary);
  const binary_sha256 = createHash("sha256").update(image).digest("hex");
  if (mode !== "local") {
    if (
      image.length < 64 ||
      !image.subarray(0, 6).equals(Buffer.from("\x7fELF\x02\x01")) ||
      image.readUInt16LE(18) !== 62
    ) {
      throw new Error("E2B requires an x86_64 Linux ELF binary.");
    }
    if (mode === "batch") requireSmoke(output, binary_sha256);
  }

  mkdirSync(output, { recursive: true, mode: 0o700 });
  const file = join(output, mode + ".jsonl");
  const fd = openSync(file, "wx", 0o600);
  const summary = { file, total: 0, baseline_passed: 0, candidate_passed: 0 };
  let failures = 0;
  try {
    for (const run of mode === "smoke" ? [smoke] : matrix()) {
      const args = [
        "--case",
        String(run.case),
        "--variant",
        run.variant,
        "--repeat",
        String(run.repeat),
      ];
      const start = performance.now();
      const { stdout, sandbox_id } =
        mode === "local"
          ? await execute(resolve(binary), args, { env: {}, timeout: commandMs })
          : await runSandbox(Sandbox, image, args);
      let result;
      try {
        result = JSON.parse(stdout);
      } catch {
        throw new Error("Expected one JSON object from the pilot.");
      }
      if (typeof result?.passed !== "boolean")
        throw new Error("Missing pilot result.passed boolean.");
      const elapsed_ms = Math.round(performance.now() - start);
      const row = { ...run, mode, binary_sha256, elapsed_ms, sandbox_id, result };
      writeSync(fd, JSON.stringify(row) + "\n");
      summary.total++;
      if (result.passed) summary[run.variant + "_passed"]++;
      else if (run.variant === "candidate") failures++;
    }
  } finally {
    closeSync(fd);
  }
  if (failures) throw new Error(`${failures} candidate failures. See ${file}`);
  return summary;
}

async function main() {
  const { positionals, values } = parseArgs({
    options: { binary: { type: "string" }, output: { type: "string" }, help: { type: "boolean" } },
    allowPositionals: true,
  });
  if (values.help) return console.log(usage);
  const [mode] = positionals;
  if (positionals.length !== 1 || !["check", "local", "smoke", "batch"].includes(mode))
    throw new Error(usage);
  if (mode !== "check" && (!values.binary || !values.output)) throw new Error(usage);
  let Sandbox;
  if (mode !== "local") {
    if (!process.env.E2B_API_KEY?.trim()) throw new Error("Set E2B_API_KEY on the host.");
    if (process.env.E2B_DEBUG?.toLowerCase() === "true")
      throw new Error("Disable E2B_DEBUG for a hosted run.");
    const { connect } = await import("./company-os-e2b/sdk.mjs");
    Sandbox = await connect().catch((err) => {
      throw remoteFailure("access check", err);
    });
    if (mode === "check") return console.log("E2B sandbox list succeeded. No sandbox created.");
  }
  console.log(JSON.stringify(await runPilot({ ...values, mode }, Sandbox)));
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main().catch((err) => {
    console.error(err.message);
    process.exitCode = 1;
  });
}
