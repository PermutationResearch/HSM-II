// The stand-in prints one line per step, followed by the number of failures.
// Its launcher uses pipefail so timeout, signals and nonzero exits still win.
import { createInterface } from "node:readline";
import { cases, coverage } from "./regressions.mjs";

const file = "microvm/standin/" + process.argv[2];
if (!Object.hasOwn(cases, file)) throw new Error("Unknown stand-in suite " + file);
const proof = coverage([file]);
let summary;
for await (const line of createInterface({ input: process.stdin })) {
  console.log(line);
  if (line.startsWith("ok   ")) proof.record(file, line.slice(5), "passed");
  if (line.startsWith("FAIL ")) process.exitCode = 1;
  if (line.trim()) summary = line;
}
if (summary !== "0 failed") throw new Error("Missing clean stand-in summary");
console.log("Historical cases passed:", proof.check());
