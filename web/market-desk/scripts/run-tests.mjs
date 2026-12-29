// Keep the serial entrypoint as the single list of commands. Each test runs
// in its own Node process, with the same flags and inherited CI reporter.
import { spawn } from "node:child_process";
import { readFileSync } from "node:fs";
import { availableParallelism } from "node:os";

const suite = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8"));
const files = new Set();
const queue = suite.scripts["test:serial"].split(" && ").map((command) => {
  if (!/^node (?:--test |--no-warnings )?tests\/[\w-]+(?:\.test)?\.mjs$/.test(command))
    throw Error("Unsupported test command: " + command);
  const args = command.split(" ").slice(1);
  const file = args.at(-1);
  if (files.has(file)) throw Error("Duplicate test command: " + command);
  files.add(file);
  return args;
});

// Start the polling intervals and the journal test’s real lsof probes early
// so their waits overlap CPU work instead of extending the tail.
const waits = new Set([
  "tests/upstream-resilience.test.mjs",
  "tests/stock-tape-browser.test.mjs",
  "tests/desk-home.test.mjs",
]);
queue.sort((a, b) => Number(waits.has(b.at(-1))) - Number(waits.has(a.at(-1))));

async function worker() {
  while (queue.length) {
    const args = queue.shift();
    const started = performance.now();
    const code = await new Promise((resolve, reject) => {
      const test = spawn(process.execPath, args, {
        stdio: "inherit",
        cwd: new URL("../", import.meta.url),
      });
      test.once("error", reject);
      test.once("close", (status) => resolve(status ?? 1));
    });
    const seconds = (performance.now() - started) / 1000;
    if (seconds >= 5) console.log(args.at(-1) + " took " + seconds.toFixed(1) + "s");
    if (code !== 0) {
      console.error(args.at(-1) + " failed with exit " + code);
      process.exitCode ||= code;
    }
  }
}
await Promise.all(Array.from({ length: Math.min(4, availableParallelism()) }, worker));
console.log("Market Desk test commands completed: " + files.size);
