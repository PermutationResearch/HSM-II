import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import test from "node:test";

const bin = process.env.BLOOD_TLA_BIN || fileURLToPath(new URL("blood-tla", import.meta.url));
const file = (name) => fileURLToPath(new URL("examples/" + name, import.meta.url));
const spec = readFileSync(file("Claim.tla"), "utf8");
const config = readFileSync(file("Claim.cfg"), "utf8");

function run(args, status = 0, input = "") {
  const r = spawnSync(bin, args, { input, encoding: "utf8", timeout: 20000 });
  assert.equal(r.status, status, r.error?.message || r.stderr || r.stdout);
  return r.stdout;
}

function rpc(requests) {
  const input = requests
    .map((r) => (typeof r === "string" ? r : JSON.stringify({ jsonrpc: "2.0", ...r })))
    .join("\n");
  return run(["mcp"], 0, input)
    .trim()
    .split("\n")
    .map((line) => JSON.parse(line));
}

const call = (id, name, args) => ({ id, method: "tools/call", params: { name, arguments: args } });

test("SANY parses and lists model operators", () => {
  assert.match(run(["parse", file("Claim.tla")]), /passed SANY/);
  assert.match(run(["symbols", file("Claim.tla")]), /Context Entry: ClaimJob/);
});

test("TLC completes a finite check and returns a real counterexample for the mutant", () => {
  const ok = JSON.parse(run(["check", file("Claim.tla"), "--json"]));
  assert.equal(ok.status, "checked");
  assert.match(ok.output, /8 distinct states found/);
  assert.equal(ok.trace, null);
  const bad = JSON.parse(run(["check", file("Claim.tla"), file("Broken.cfg"), "--json"], 1));
  assert.equal(bad.status, "violation");
  assert.match(bad.output, /OneOwner is violated/);
  assert.equal(bad.trace.counterexample.state.length, 5);
  assert.deepEqual(bad.trace.counterexample.state.at(-1)[1].running.sort(), ["Agent", "Chat"]);
  const [replay] = rpc([call("trace", "replay", { trace: bad.trace })]);
  assert.equal(replay.id, "trace");
  assert.match(replay.result.content[0].text, /5 \/ 5  ClaimJob/);
});

test("simulation is clearly labelled and explore includes the sample", () => {
  for (const mode of ["smoke", "explore"]) {
    const result = JSON.parse(run([mode, file("Claim.tla"), "--json"]));
    assert.equal(result.status, "simulated");
    assert.match(result.output, mode === "smoke" ? /50 traces generated/ : /STATE_2 ==/);
  }
});

test("MCP negotiates, skips notifications and recovers after invalid input", () => {
  const rows = rpc([
    { id: 0, method: "initialize", params: { protocolVersion: "2025-06-18" } },
    { method: "notifications/initialized" },
    { id: 1, method: "tools/list" },
    "{",
    call(2, "unknown", {}),
    call(3, "check", { spec }),
    call(4, "parse", { spec: spec.replace("Cardinality(running)", "Undefined") }),
    call(5, "check", { spec, config }),
    call(6, "check", { spec, config: "INIT NoSuchState\nNEXT Next" }),
    call(7, "replay", { trace: {} }),
    { id: 8, method: "ping" },
  ]);
  assert.equal(rows.length, 10);
  assert.equal(rows[0].result.serverInfo.name, "blood-tla");
  assert.deepEqual(rows[1].result.tools.map((x) => x.name).sort(), [
    "check",
    "explore",
    "parse",
    "replay",
    "smoke",
    "symbols",
  ]);
  assert.equal(rows[2].error.code, -32700);
  assert.equal(rows[3].error.code, -32602);
  for (const i of [4, 5, 7, 8]) assert.equal(rows[i].result.isError, true);
  assert.match(rows[5].result.content[0].text, /Undefined/);
  assert.equal(rows[6].result.structuredContent.status, "checked");
  assert.deepEqual(rows[9].result, {});
});
