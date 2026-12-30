#!/usr/bin/env node
// Build one real test executable, then replay its exact bytes on owned fixtures.
import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import {
  chmodSync,
  closeSync,
  constants,
  copyFileSync,
  createReadStream,
  mkdirSync,
  openSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import { join, resolve } from "node:path";

const BUILD_TIMEOUT_MS = 2 * 60 * 60 * 1000;
const EXPECTED_TESTS = 51;
async function sha256(path) {
  const hash = createHash("sha256");
  for await (const bytes of createReadStream(path)) hash.update(bytes);
  return hash.digest("hex");
}
function save(path, value) {
  writeFileSync(path, `${JSON.stringify(value, null, 2)}\n`, { mode: 0o600 });
}
function redact(text) {
  const secrets = new Set();
  for (const [key, value] of Object.entries(process.env)) {
    if (!value || !/(?:DATABASE_URL|PASSWORD|BEARER_TOKEN|PRINCIPAL_TOKEN)$/.test(key)) continue;
    secrets.add(value);
    if (key.endsWith("DATABASE_URL")) {
      try {
        secrets.add(decodeURIComponent(new URL(value).password));
      } catch {
        /* Not a URL. */
      }
    }
  }
  for (const secret of [...secrets].filter(Boolean).sort((a, b) => b.length - a.length)) {
    text = text.replaceAll(secret, "<redacted>");
  }
  return text;
}

async function build(checkout, manifest, directory) {
  mkdirSync(directory, { mode: 0o700 });
  const stdoutPath = join(directory, "cargo-artifacts.jsonl");
  const stderrPath = join(directory, "cargo-build.stderr.log");
  const stdout = openSync(stdoutPath, "wx", 0o600);
  const stderr = openSync(stderrPath, "wx", 0o600);
  const argv = [
    "scripts/cargo-reliable.sh",
    "test",
    "--manifest-path",
    manifest,
    "--locked",
    "--offline",
    "--test",
    "governed_analytics_http",
    "--no-run",
    "--message-format=json",
  ];
  let result;
  try {
    result = spawnSync("bash", argv, {
      cwd: checkout,
      env: {
        ...process.env,
        HSM_CARGO_ENGINE: "cargo",
        RUSTC_WRAPPER: "",
        CARGO_BUILD_RUSTC_WRAPPER: "",
        RUSTC_WORKSPACE_WRAPPER: "",
        CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER: "",
      },
      stdio: ["ignore", stdout, stderr],
      timeout: BUILD_TIMEOUT_MS,
    });
  } finally {
    closeSync(stdout);
    closeSync(stderr);
    for (const path of [stdoutPath, stderrPath]) {
      writeFileSync(path, redact(readFileSync(path, "utf8")), { mode: 0o600 });
    }
  }
  const buildResult = {
    status: result.status === 0 && !result.error ? "passed" : "failed",
    exit_code: result.status,
    signal: result.signal,
    error: result.error?.message,
    command: ["bash", ...argv],
    stdout: stdoutPath,
    stderr: stderrPath,
  };
  save(join(directory, "build.json"), buildResult);
  if (buildResult.status !== "passed") {
    throw new Error(`HTTP executable build failed; inspect ${stderrPath} and ${stdoutPath}`);
  }
  const artifacts = readFileSync(stdoutPath, "utf8")
    .split("\n")
    .flatMap((line) => {
      try {
        const row = JSON.parse(line);
        return row.reason === "compiler-artifact" &&
          row.target?.name === "governed_analytics_http" &&
          row.target.kind?.includes("test") &&
          row.profile?.test &&
          row.executable
          ? [row]
          : [];
      } catch {
        return [];
      }
    });
  const executables = [...new Set(artifacts.map((row) => row.executable))];
  if (executables.length !== 1)
    throw new Error(`expected one HTTP test executable, found ${executables.length}`);
  const source = executables[0];
  const executable = join(directory, "governed_analytics_http");
  const originalDigest = await sha256(source);
  copyFileSync(source, executable, constants.COPYFILE_EXCL);
  chmodSync(executable, 0o500);
  const copiedDigest = await sha256(executable);
  if (originalDigest !== copiedDigest)
    throw new Error("copied HTTP executable digest differs from Cargo artifact");
  save(join(directory, "executable.json"), {
    schema: "hsm.governed_analytics.http_executable.v1",
    executable,
    sha256: copiedDigest,
    cargo_artifact: source,
    cargo_package_id: artifacts[0].package_id,
    expected_tests: EXPECTED_TESTS,
    manifest,
    manifest_sha256: await sha256(manifest),
    root_lock_sha256: await sha256(join(checkout, "Cargo.lock")),
  });
  console.log(`Built and retained one HTTP test executable: sha256:${copiedDigest}`);
}

async function run(directory) {
  const kind = process.env.HSM_INTEGRATION_DATABASE_KIND;
  if (!["fresh", "upgrade"].includes(kind))
    throw new Error("run requires an owned fresh or upgrade fixture");
  if (
    !/^\/(?:private\/)?tmp\/cos-integration-pg-[A-Za-z0-9]+\/socket$/.test(
      process.env.HSM_INTEGRATION_FIXTURE_PG_SOCKET ?? "",
    )
  ) {
    throw new Error("run requires the isolated integration fixture socket");
  }
  const metadata = JSON.parse(readFileSync(join(directory, "executable.json"), "utf8"));
  const executable = join(directory, "governed_analytics_http");
  if (metadata.executable !== executable || metadata.expected_tests !== EXPECTED_TESTS) {
    throw new Error("unexpected retained HTTP executable contract");
  }
  const before = await sha256(executable);
  if (before !== metadata.sha256)
    throw new Error("HTTP executable changed before fixture execution");
  const result = spawnSync(executable, ["--ignored", "--test-threads=1", "--nocapture"], {
    env: { ...process.env, RUST_MIN_STACK: "8388608" },
    encoding: "utf8",
    timeout: 10 * 60 * 1000,
    maxBuffer: 64 * 1024 * 1024,
  });
  const stdout = redact(result.stdout ?? "");
  const stderr = redact(result.stderr ?? "");
  writeFileSync(join(directory, `${kind}.stdout.log`), stdout, { mode: 0o600 });
  writeFileSync(join(directory, `${kind}.stderr.log`), stderr, { mode: 0o600 });
  const after = await sha256(executable);
  const summaries = [
    ...stdout.matchAll(
      /^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out;/gm,
    ),
  ];
  const summary = summaries.length === 1 ? summaries[0] : null;
  const passed =
    !result.error &&
    result.status === 0 &&
    before === after &&
    summary?.[1] === "ok" &&
    Number(summary[2]) === EXPECTED_TESTS &&
    summary.slice(3, 7).every((value) => Number(value) === 0);
  save(join(directory, `${kind}.json`), {
    schema: "hsm.governed_analytics.http_replay.v1",
    status: passed ? "passed" : "failed",
    fixture: kind,
    exit_code: result.status,
    signal: result.signal,
    error: result.error?.message,
    executable_sha256_before: before,
    executable_sha256_after: after,
    expected_executable_sha256: metadata.sha256,
    rust_min_stack: 8388608,
    tests_passed: summary ? Number(summary[2]) : null,
    tests_failed: summary ? Number(summary[3]) : null,
    expected_tests: EXPECTED_TESTS,
    cargo_invoked: false,
  });
  process.stdout.write(stdout);
  process.stderr.write(stderr);
  if (!passed)
    throw new Error(
      `HTTP ${kind} replay requires exactly ${EXPECTED_TESTS} passed, zero failed/skipped and unchanged executable bytes`,
    );
}

try {
  const [mode, ...args] = process.argv.slice(2);
  if (mode === "build" && args.length === 3) await build(...args.map((path) => resolve(path)));
  else if (mode === "run" && args.length === 1) await run(resolve(args[0]));
  else
    throw new Error("usage: driver build CHECKOUT MANIFEST EVIDENCE_DIR | driver run EVIDENCE_DIR");
} catch (error) {
  console.error(redact(error.message));
  process.exitCode = 1;
}
