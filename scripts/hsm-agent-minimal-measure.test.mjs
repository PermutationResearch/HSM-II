import assert from "node:assert/strict";
import { chmod, mkdtemp, mkdir, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import test from "node:test";

const measureUrl = new URL("./hsm-agent-minimal-measure.sh", import.meta.url);
const measure = await readFile(measureUrl, "utf8");
const regression = await readFile(
  new URL("./hsm-agent-minimal-regression.sh", import.meta.url),
  "utf8",
);

async function runRegressionWithMeasurement(measurement, env = {}) {
  const fixtureRoot = await mkdtemp(join(tmpdir(), "hsm-agent-regression-test-"));
  const scriptsDir = join(fixtureRoot, "scripts");
  await mkdir(scriptsDir);
  await writeFile(join(scriptsDir, "hsm-agent-minimal-regression.sh"), regression);
  await writeFile(
    join(scriptsDir, "hsm-agent-minimal-measure.sh"),
    `#!/usr/bin/env bash\nprintf '%s\\n' '${measurement.replaceAll("'", "'\\''")}'\n`,
  );
  try {
    return spawnSync(
      "bash",
      [join(scriptsDir, "hsm-agent-minimal-regression.sh"), "/tmp/hsm_agent"],
      {
        encoding: "utf8",
        env: {
          ...process.env,
          HSM_AGENT_STARTUP_BUDGET_MS: "20",
          HSM_AGENT_REQUIRE_SYSCALL_TRACE: "0",
          ...env,
        },
      },
    );
  } finally {
    await rm(fixtureRoot, { recursive: true, force: true });
  }
}

const unavailableTraceMeasurement = String.raw`binary.sha256=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
source.release_graph_fingerprint=bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
source.git_revision=cccccccccccccccccccccccccccccccccccccccc
source.git_dirty=false
binary.stripped=true
pre_input.command=/tmp/hsm_agent
pre_input.pid=123
pre_input.ready_pid=123
pre_input.pid_verified=true
pre_input.rss_kib=1024
pre_input.threads=1
post_input_pre_provider.status=measured
post_input_pre_provider.pid=456
post_input_pre_provider.ready_pid=456
post_input_pre_provider.pid_verified=true
post_input_pre_provider.rss_kib=2048
post_input_pre_provider.threads=1
cold_launch.p95_ms=99.000
probe=unavailable`;

const strictStdinTraceMeasurement = unavailableTraceMeasurement
  .replace("cold_launch.p95_ms=99.000", "cold_launch.p95_ms=10.000")
  .replace(
    "probe=unavailable",
    String.raw`probe=strace
syscalls.scope=stdin-blocked-process-launch-through-input-acceptance
syscalls.stdin_blocked_ready=true
syscalls.acceptance_observed=true
network_calls_before_input_acceptance=0
filesystem_mutation_calls_before_input_acceptance=0
unexpected_application_file_calls_before_input_acceptance=0`,
  );

test("p95 budget is enforced when syscall tracing is unavailable", async () => {
  const result = await runRegressionWithMeasurement(unavailableTraceMeasurement);
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stderr, /p95=99\.000 ms exceeds budget=20 ms/);
});

test("strict regression accepts only marker-bounded stdin syscall proof", async () => {
  const result = await runRegressionWithMeasurement(strictStdinTraceMeasurement, {
    HSM_AGENT_REQUIRE_SYSCALL_TRACE: "1",
  });
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /minimal regression: passed/);
});

test("strict regression rejects an unavailable syscall proof after p95 passes", async () => {
  const measurement = unavailableTraceMeasurement.replace(
    "cold_launch.p95_ms=99.000",
    "cold_launch.p95_ms=10.000",
  );
  const result = await runRegressionWithMeasurement(measurement, {
    HSM_AGENT_REQUIRE_SYSCALL_TRACE: "1",
  });
  assert.equal(result.status, 2, result.stderr);
  assert.match(result.stderr, /syscall probe is unavailable; no syscall pass is claimed/);
});

test("regression rejects a post-input pre-provider PID mismatch", async () => {
  const measurement = unavailableTraceMeasurement
    .replace("cold_launch.p95_ms=99.000", "cold_launch.p95_ms=10.000")
    .replace("post_input_pre_provider.ready_pid=456", "post_input_pre_provider.ready_pid=457");
  const result = await runRegressionWithMeasurement(measurement);
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stderr, /post-input pre-provider PID self-verification failed/);
});

test("regression enforces the post-input pre-provider RSS budget", async () => {
  const measurement = unavailableTraceMeasurement
    .replace("cold_launch.p95_ms=99.000", "cold_launch.p95_ms=10.000")
    .replace("post_input_pre_provider.rss_kib=2048", "post_input_pre_provider.rss_kib=9217");
  const result = await runRegressionWithMeasurement(measurement);
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stderr, /post-input pre-provider RSS=9217 KiB exceeds budget=9216 KiB/);
});

test("regression enforces one post-input pre-provider thread", async () => {
  const measurement = unavailableTraceMeasurement
    .replace("cold_launch.p95_ms=99.000", "cold_launch.p95_ms=10.000")
    .replace("post_input_pre_provider.threads=1", "post_input_pre_provider.threads=2");
  const result = await runRegressionWithMeasurement(measurement);
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stderr, /post-input pre-provider thread count=2, expected one/);
});

test("cold launch samples process launch through stdin acceptance", async () => {
  const fixtureRoot = await mkdtemp(join(tmpdir(), "hsm-agent-measure-test-"));
  const fakeBinary = join(fixtureRoot, "hsm_agent");
  const fakeTools = join(fixtureRoot, "tools");
  await mkdir(fakeTools);
  await writeFile(
    fakeBinary,
    String.raw`#!/usr/bin/env bash
set -euo pipefail
for arg in "$@"; do
  if [[ "$arg" == "--prompt" ]]; then
    printf 'fake hsm_agent: argv prompt is forbidden\n' >&2
    exit 64
  fi
done
timestamp() { perl -MTime::HiRes -e 'printf "%.9f", Time::HiRes::time'; }
if [[ -n "$(printenv HSM_AGENT_STARTUP_TRACE 2>/dev/null || true)" ]]; then
  printf 'hsm-agent: pre-input-ready-at=%s pid=%s\n' "$(timestamp)" "$$" >&2
fi
IFS= read -r input
if [[ -n "$(printenv HSM_AGENT_STARTUP_TRACE 2>/dev/null || true)" ]]; then
  printf 'hsm-agent: input-accepted-at=%s\n' "$(timestamp)" >&2
fi
if [[ -n "$(printenv HSM_AGENT_PRE_PROVIDER_PROBE 2>/dev/null || true)" ]]; then
  printf 'hsm-agent: pre-provider-ready-at=%s pid=%s\n' "$(timestamp)" "$$" >&2
  IFS= read -r release
fi
`,
  );
  await writeFile(join(fakeTools, "uname"), "#!/usr/bin/env bash\nprintf 'Linux\\n'\n");
  await writeFile(
    join(fakeTools, "cargo"),
    "#!/usr/bin/env bash\nprintf 'hsm-agent-cli v0.0.0 (fixture)\\n'\n",
  );
  await writeFile(join(fakeTools, "pygount"), "#!/usr/bin/env bash\nexit 0\n");
  await writeFile(
    join(fakeTools, "ps"),
    String.raw`#!/usr/bin/env bash
case "$*" in
  *command=*) printf 'hsm_agent\n' ;;
  *rss=*) printf '4096\n' ;;
  *-M*) printf 'PID THREAD\n1 main\n' ;;
esac
`,
  );
  await writeFile(
    join(fakeTools, "strace"),
    String.raw`#!/usr/bin/env bash
set -euo pipefail
trace_path=""
while (( $# )); do
  case "$1" in
    -o) trace_path="$2"; shift 2 ;;
    -s|-e) shift 2 ;;
    -f|-ttt) shift ;;
    *) break ;;
  esac
done
set +e
"$@"
status=$?
set -e
printf '%s\n' \
  '100 1.000 openat(AT_FDCWD, "/etc/ld.so.cache", O_RDONLY) = 3' \
  '100 1.100 write(2, "hsm-agent: pre-input-ready-at=1.100 pid=100\\n", 55) = 55' \
  '100 1.200 write(2, "hsm-agent: input-accepted-at=1.200\\n", 46) = 46' \
  >"$trace_path"
exit "$status"
`,
  );
  await chmod(fakeBinary, 0o755);
  await chmod(join(fakeTools, "uname"), 0o755);
  await chmod(join(fakeTools, "cargo"), 0o755);
  await chmod(join(fakeTools, "pygount"), 0o755);
  await chmod(join(fakeTools, "ps"), 0o755);
  await chmod(join(fakeTools, "strace"), 0o755);
  try {
    const result = spawnSync("bash", [fileURLToPath(measureUrl), fakeBinary], {
      encoding: "utf8",
      env: {
        ...process.env,
        HSM_AGENT_STARTUP_SAMPLES: "2",
        PATH: `${fakeTools}:${process.env.PATH}`,
      },
      timeout: 30_000,
    });
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.stdout, /cold_launch\.input_kind=stdin/);
    assert.match(result.stdout, /cold_launch\.metric=process-launch-to-input-acceptance/);
    assert.match(result.stdout, /cold_launch\.p95_ms=[0-9.]+/);
    assert.match(result.stdout, /post_input_pre_provider\.status=measured/);
    assert.match(result.stdout, /post_input_pre_provider\.pid=[0-9]+/);
    assert.match(result.stdout, /post_input_pre_provider\.ready_pid=[0-9]+/);
    assert.match(result.stdout, /post_input_pre_provider\.pid_verified=true/);
    assert.match(result.stdout, /post_input_pre_provider\.rss_kib=4096/);
    assert.match(result.stdout, /post_input_pre_provider\.threads=1/);
    assert.doesNotMatch(result.stdout, /post_input_pre_provider\.required_marker=/);
    assert.match(result.stdout, /probe=strace/);
    assert.match(
      result.stdout,
      /syscalls\.scope=stdin-blocked-process-launch-through-input-acceptance/,
    );
    assert.match(result.stdout, /syscalls\.stdin_blocked_ready=true/);
    assert.match(result.stdout, /syscalls\.acceptance_observed=true/);
    assert.match(result.stdout, /network_calls_before_input_acceptance=0/);
    assert.match(result.stdout, /unexpected_application_file_calls_before_input_acceptance=0/);
  } finally {
    await rm(fixtureRoot, { recursive: true, force: true });
  }
});

test("pre-input measurement waits for a self-identified binary PID", () => {
  assert.match(measure, /exec 9<>"\$fifo_path"/);
  assert.match(measure, /<&9 9>&-/);
  assert.match(measure, /pre-input-ready-at=/);
  assert.match(measure, /ready_pid.*probe_pid/s);
  assert.doesNotMatch(measure, /sleep 0\.05/);
  assert.doesNotMatch(measure, /<"\$fifo_path"/);
  assert.match(regression, /pre_input\.ready_pid=/);
  assert.match(regression, /pid_verified.*true/s);
});

test("cold launch, RSS, provenance, and LOC are separate measurements", () => {
  assert.match(measure, /\[pre-input\]/);
  assert.match(measure, /\[cold-launch\]/);
  assert.match(measure, /cold_launch\.input_kind=stdin/);
  assert.match(measure, /binary\.sha256=/);
  assert.match(measure, /source\.release_graph_fingerprint=/);
  assert.match(measure, /profile=release-source/);
  assert.match(measure, /profile=optional-hosted-wasm-fetch/);
  assert.match(measure, /profile=optional-tool-features/);
  assert.match(measure, /rg -v '\/js_fetch\\\.rs\$'/);
});

test("syscall probes cover filesystem and network without misusing dtruss output flags", () => {
  assert.match(measure, /strace -f -ttt -s 256 -e trace=%network,%file,write/);
  assert.match(measure, /filesystem_mutation_calls_before_input_acceptance=/);
  assert.match(measure, /unexpected_application_file_calls_before_input_acceptance=/);
  assert.doesNotMatch(measure, /dtruss[^\n]*-o "\$trace_path"/);
  assert.doesNotMatch(measure, /printf 'probe=dtruss\\n'/);
  assert.match(measure, /probe=dtruss-unavailable/);
  assert.match(regression, /HSM_AGENT_REQUIRE_SYSCALL_TRACE/);
  assert.match(regression, /stdin-blocked-process-launch-through-input-acceptance/);
});
