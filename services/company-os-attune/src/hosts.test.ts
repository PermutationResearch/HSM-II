import assert from "node:assert/strict";
import { type ChildProcess, execFile as execFileCallback, spawn } from "node:child_process";
import { chmod, mkdir, mkdtemp, readFile, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { promisify } from "node:util";

import { HOSTS, freeLoopbackPort } from "./hosts.js";

const execFile = promisify(execFileCallback);
const tasksManagerLauncher = path.resolve(
  import.meta.dirname,
  "..",
  "scripts",
  "chatgpt-tasks-manager-launcher.sh",
);

// A copy of /bin/sleep is SIGKILLed at launch by macOS launch constraints, so the
// fake host runs the real /bin/sleep under its own path as argv[0]: ps then shows
// the command line the launcher matches against HSM_CODEX_BINARY.
async function writeFakeHost(file: string): Promise<void> {
  await writeFile(file, `#!/bin/bash\nexec -a "$0" /bin/sleep "$@"\n`);
  await chmod(file, 0o755);
}

async function startFakeHost(file: string): Promise<ChildProcess> {
  const running = spawn(file, ["30"], { stdio: "ignore" });
  for (let attempt = 0; attempt < 200; attempt += 1) {
    const { stdout } = await execFile("/bin/ps", [
      "-o",
      "command=",
      "-p",
      String(running.pid),
    ]).catch(() => ({ stdout: "" }));
    if (stdout.trim() === `${file} 30`) return running;
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
  running.kill("SIGTERM");
  throw new Error(`fake host ${file} never appeared in ps`);
}

async function readEventually(file: string): Promise<string> {
  let error: unknown;
  for (let attempt = 0; attempt < 40; attempt += 1) {
    try {
      return await readFile(file, "utf8");
    } catch (candidate) {
      error = candidate;
      await new Promise((resolve) => setTimeout(resolve, 10));
    }
  }
  throw error;
}

test("Codex host recognizes both current macOS bundle names", () => {
  assert.deepEqual(HOSTS.codex.binaries.slice(0, 2), [
    "/Applications/Codex.app/Contents/MacOS/Codex",
    "/Applications/ChatGPT.app/Contents/MacOS/ChatGPT",
  ]);
});

test("automatic CDP ports are allocated on loopback", async () => {
  const port = await freeLoopbackPort();
  assert.ok(Number.isInteger(port));
  assert.ok(port > 0 && port <= 65_535);
});

test("the Codex launcher refuses to disturb an already-running app", async () => {
  const script = await readFile(
    path.resolve(import.meta.dirname, "..", "scripts", "attune-codex.sh"),
    "utf8",
  );
  assert.ok(script.indexOf("command -v node") < script.indexOf("if codex_running"));
  assert.match(script, /\/opt\/homebrew\/bin\/node/);
  assert.match(script, /\/usr\/local\/bin\/node/);
  assert.match(script, /ESBUILD_BINARY_PATH/);
  assert.ok(script.indexOf("ESBUILD_BINARY_PATH") < script.indexOf("if codex_running"));
  assert.doesNotMatch(script, /launchctl/);
  assert.match(script, /already running/i);
  assert.match(script, /HSM_ATTUNE_LAUNCH_ONLY/);
  assert.ok(
    script.indexOf(`printf '%s\\n' "$CDP_PORT"`) < script.indexOf("HSM_ATTUNE_LAUNCH_ONLY"),
    "launch-only mode must publish the verified loopback port before returning",
  );
  assert.doesNotMatch(script, /osascript|HSM_CODEX_FORCE_RESTART|kill -KILL|kill "\$pid"/);
});

test("the automatic Codex helper attaches only to an existing endpoint and never relaunches", async () => {
  const script = await readFile(
    path.resolve(import.meta.dirname, "..", "scripts", "codex-kanban-supervisor.sh"),
    "utf8",
  );
  assert.match(script, /ATTACH_RETRY_SECONDS/);
  assert.match(script, /attaching Tasks Manager sidecar/);
  assert.match(script, /--port "\$port"/);
  assert.ok(
    script.indexOf("if cdp_ready") < script.indexOf("attaching Tasks Manager sidecar"),
    "a ready CDP endpoint should attach the sidecar directly instead of relaunching Codex",
  );
  assert.match(script, /leaving (the )?app untouched/i);
  assert.doesNotMatch(script, /attune-codex\.sh|HSM_CODEX_FORCE_RESTART|osascript/);
  assert.match(script, /127\.0\.0\.1/);
  assert.doesNotMatch(script, /launchctl|KeepAlive/);
});

test("the installed app source is a Dock launcher rather than a forever-running supervisor", async () => {
  const app = path.resolve(import.meta.dirname, "..", "macos", "Codex Kanban.app", "Contents");
  const executable = await readFile(path.join(app, "MacOS", "codex-kanban"), "utf8");
  const plist = await readFile(path.join(app, "Info.plist"), "utf8");
  assert.match(executable, /chatgpt-tasks-manager-launcher\.sh/);
  assert.doesNotMatch(executable, /exec .*codex-kanban-supervisor\.sh/);
  assert.match(plist, /<string>ChatGPT Tasks Manager<\/string>/);
  assert.match(plist, /<key>CFBundleIconFile<\/key>\s*<string>icon-chatgpt\.icns<\/string>/);
});

test("the Dock launcher explains a missing CDP endpoint without stopping ChatGPT", async (context) => {
  const scratch = await mkdtemp(path.join(os.tmpdir(), "attune-dock-running-"));
  const fakeBinary = path.join(scratch, "ChatGPT");
  const fakeOpen = path.join(scratch, "open");
  const fakeDialog = path.join(scratch, "osascript");
  const marker = path.join(scratch, "open-args");
  const dialogMarker = path.join(scratch, "dialog-args");
  await writeFakeHost(fakeBinary);
  await writeFile(fakeOpen, `#!/bin/bash\nprintf '%s\\n' "$*" >"$HSM_TEST_MARKER"\n`);
  await writeFile(
    fakeDialog,
    `#!/bin/bash\nprintf '%s\\n' "$*" >"$HSM_TEST_DIALOG_MARKER"\nexit 1\n`,
  );
  await chmod(fakeOpen, 0o755);
  await chmod(fakeDialog, 0o755);
  const running = await startFakeHost(fakeBinary);
  context.after(() => running.kill("SIGTERM"));

  await execFile("/bin/bash", [tasksManagerLauncher], {
    env: {
      ...process.env,
      HSM_ATTUNE_ROOT: path.join(scratch, "attune"),
      HSM_ATTUNE_LOG_FILE: path.join(scratch, "attune.log"),
      HSM_CODEX_BINARY: fakeBinary,
      HSM_OPEN_BINARY: fakeOpen,
      HSM_DIALOG_BINARY: fakeDialog,
      HSM_CODEX_CDP_PORT_FILE: path.join(scratch, "missing.port"),
      HSM_TEST_MARKER: marker,
      HSM_TEST_DIALOG_MARKER: dialogMarker,
    },
  });

  assert.match(await readFile(dialogMarker, "utf8"), /Restart with Tasks Manager/);
  assert.equal((await readFile(marker, "utf8")).trim(), "-b com.openai.codex");
  assert.equal(running.exitCode, null, "the existing process must remain alive");
});

test("the Dock launcher relaunches only after explicit Tasks Manager confirmation", async (context) => {
  const scratch = await mkdtemp(path.join(os.tmpdir(), "attune-dock-confirmed-"));
  const root = path.join(scratch, "attune");
  const scripts = path.join(root, "scripts");
  const fakeBinary = path.join(scratch, "ChatGPT");
  const fakeDialog = path.join(scratch, "osascript");
  const preflightMarker = path.join(scratch, "preflight-ran");
  const launchMarker = path.join(scratch, "launch-mode");
  const supervisorMarker = path.join(scratch, "supervisor-started");
  await mkdir(scripts, { recursive: true });
  await writeFakeHost(fakeBinary);
  await writeFile(
    fakeDialog,
    `#!/bin/bash
if [[ "$*" == *"display dialog"* ]]; then
  printf 'button returned:Restart with Tasks Manager\\n'
  exit 0
fi
if [[ "$*" == *"to quit"* ]]; then
  kill "$HSM_TEST_TARGET_PID"
  exit 0
fi
exit 1
`,
  );
  await writeFile(
    path.join(scripts, "attune-codex.sh"),
    `#!/bin/bash
if [[ ! -f "$HSM_TEST_PREFLIGHT_MARKER" ]]; then
  printf 'ready\\n' >"$HSM_TEST_PREFLIGHT_MARKER"
  exit 2
fi
printf '%s\\n' "$HSM_ATTUNE_LAUNCH_ONLY" >"$HSM_TEST_LAUNCH_MARKER"
`,
  );
  await writeFile(
    path.join(scripts, "codex-kanban-supervisor.sh"),
    `#!/bin/bash\nprintf 'started\\n' >"$HSM_TEST_SUPERVISOR_MARKER"\n`,
  );
  await chmod(fakeDialog, 0o755);
  await chmod(path.join(scripts, "attune-codex.sh"), 0o755);
  await chmod(path.join(scripts, "codex-kanban-supervisor.sh"), 0o755);
  const running = await startFakeHost(fakeBinary);
  context.after(() => running.kill("SIGTERM"));

  await execFile("/bin/bash", [tasksManagerLauncher], {
    env: {
      ...process.env,
      HSM_ATTUNE_ROOT: root,
      HSM_CODEX_BINARY: fakeBinary,
      HSM_DIALOG_BINARY: fakeDialog,
      HSM_CODEX_CDP_PORT_FILE: path.join(scratch, "missing.port"),
      HSM_TEST_TARGET_PID: String(running.pid),
      HSM_TEST_PREFLIGHT_MARKER: preflightMarker,
      HSM_TEST_LAUNCH_MARKER: launchMarker,
      HSM_TEST_SUPERVISOR_MARKER: supervisorMarker,
      HSM_ATTUNE_LOG_FILE: path.join(scratch, "attune.log"),
    },
  });

  assert.equal((await readFile(launchMarker, "utf8")).trim(), "1");
  assert.equal((await readEventually(supervisorMarker)).trim(), "started");
});

test("the Dock launcher cold-starts through verified launch-only mode", async () => {
  const scratch = await mkdtemp(path.join(os.tmpdir(), "attune-dock-cold-"));
  const root = path.join(scratch, "attune");
  const scripts = path.join(root, "scripts");
  const fakeBinary = path.join(scratch, "ChatGPT");
  const launchMarker = path.join(scratch, "launch-mode");
  const supervisorMarker = path.join(scratch, "supervisor-started");
  await mkdir(scripts, { recursive: true });
  await writeFakeHost(fakeBinary);
  await writeFile(
    path.join(scripts, "attune-codex.sh"),
    `#!/bin/bash\nprintf '%s\\n' "$HSM_ATTUNE_LAUNCH_ONLY" >"$HSM_TEST_LAUNCH_MARKER"\n`,
  );
  await writeFile(
    path.join(scripts, "codex-kanban-supervisor.sh"),
    `#!/bin/bash\nprintf 'started\\n' >"$HSM_TEST_SUPERVISOR_MARKER"\n`,
  );
  await chmod(path.join(scripts, "attune-codex.sh"), 0o755);
  await chmod(path.join(scripts, "codex-kanban-supervisor.sh"), 0o755);

  await execFile("/bin/bash", [tasksManagerLauncher], {
    env: {
      ...process.env,
      HSM_ATTUNE_ROOT: root,
      HSM_CODEX_BINARY: fakeBinary,
      HSM_TEST_LAUNCH_MARKER: launchMarker,
      HSM_TEST_SUPERVISOR_MARKER: supervisorMarker,
      HSM_ATTUNE_LOG_FILE: path.join(scratch, "attune.log"),
    },
  });

  assert.equal((await readFile(launchMarker, "utf8")).trim(), "1");
  assert.equal((await readEventually(supervisorMarker)).trim(), "started");
});
