#!/usr/bin/env node
// POSIX command budget: one owned process group, one execution, no retries.
import { spawn } from "node:child_process";
import { appendFileSync } from "node:fs";
import { constants } from "node:os";
import { performance } from "node:perf_hooks";

function options(argv) {
  const separator = argv.indexOf("--");
  if (separator < 0 || separator === argv.length - 1)
    throw new Error("a nonempty command after -- is required");
  let seconds;
  let label;
  for (let index = 0; index < separator; index += 2) {
    const flag = argv[index];
    const value = argv[index + 1];
    if (index + 1 >= separator) throw new Error(`missing value for ${flag}`);
    if (flag === "--seconds") seconds = Number(value);
    else if (flag === "--label") label = value;
    else throw new Error(`unknown option: ${flag}`);
  }
  if (!Number.isFinite(seconds) || seconds <= 0 || seconds * 1000 > 2_147_483_647) {
    throw new Error("--seconds must be positive and fit a POSIX runner timer");
  }
  if (!label?.trim()) throw new Error("--label must be nonempty");
  const command = argv.slice(separator + 1);
  if (!command[0].trim()) throw new Error("command must be nonempty");
  if (process.platform === "win32")
    throw new Error("ci-budget requires POSIX process groups (Linux/macOS)");
  return { seconds, label, command };
}

function recordTiming(record) {
  try {
    const line = `${JSON.stringify(record)}\n`;
    if (process.env.CI_TIMING_FILE) appendFileSync(process.env.CI_TIMING_FILE, line);
    else process.stderr.write(line);
    return record.exit;
  } catch (error) {
    console.error(`ci-budget: could not record timing: ${error.message}`);
    return record.exit || 1;
  }
}

async function run({ seconds, label, command }) {
  const start = performance.now();
  const env = { ...process.env };
  // A parent Node test runner's marker makes nested node --test skip its files.
  delete env.NODE_TEST_CONTEXT;
  const child = spawn(command[0], command.slice(1), { env, detached: true, stdio: "inherit" });
  let timedOut = false;
  let startError;
  let interruptedExit;
  const killGroup = () => {
    if (!child.pid) return;
    try {
      process.kill(-child.pid, "SIGKILL");
    } catch (error) {
      if (error.code !== "ESRCH") throw error;
    }
  };
  const timer = setTimeout(() => {
    timedOut = true;
    killGroup();
  }, seconds * 1000);
  const onInterrupt = () => {
    interruptedExit = 130;
    killGroup();
  };
  const onTerminate = () => {
    interruptedExit = 143;
    killGroup();
  };
  process.once("SIGINT", onInterrupt);
  process.once("SIGTERM", onTerminate);
  return await new Promise((resolve) => {
    child.once("error", (error) => {
      startError = error;
      console.error(`ci-budget: command could not start (${error.code ?? "unknown error"})`);
    });
    child.once("close", (code, signal) => {
      clearTimeout(timer);
      process.removeListener("SIGINT", onInterrupt);
      process.removeListener("SIGTERM", onTerminate);
      const elapsed = (performance.now() - start) / 1000;
      // The timer already signalled the entire group. Only send a signal here
      // when the close event won the race with an overdue timer.
      if (!timedOut && elapsed > seconds) {
        timedOut = true;
        killGroup();
      }
      const exit = startError
        ? startError.code === "ENOENT"
          ? 127
          : 126
        : (interruptedExit ??
          (code !== null && code !== 0
            ? code
            : timedOut
              ? 124
              : signal
                ? 128 + (constants.signals[signal] ?? 0)
                : 0));
      resolve(recordTiming({ label, elapsed, budget: seconds, exit, timedOut }));
    });
  });
}

try {
  const configuration = options(process.argv.slice(2));
  process.exitCode = await run(configuration);
} catch (error) {
  console.error(`ci-budget: ${error.message}`);
  process.exitCode = 2;
}
