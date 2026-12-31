// Exercise the actual chat loop against an isolated OMP protocol peer.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { test } from "node:test";

const agent = resolve(process.env.AGENT_BIN ?? join(import.meta.dirname, "agent"));
const peer = String.raw`#!/usr/bin/env node
const { appendFileSync } = require("node:fs");
const args = process.argv.slice(2);
const log = row => appendFileSync(process.env.RECEIPTS, JSON.stringify({pid: process.pid, ...row}) + "\n");
const send = row => console.log(JSON.stringify(row));
const flag = name => args.includes(name) ? args[args.indexOf(name) + 1] : null;
log({kind:"start", mode:flag("--mode"), print:args.includes("--print"), resume:args.includes("--continue"),
     effort:flag("--thinking"), cap:flag("--max-cost"), model:flag("--model"), server:flag("--only-mcp"),
     isolated:["--tools=", "--no-skills", "--no-extensions", "--no-rules", "--no-context-files"].every(a => args.includes(a))});
let count = 0;
function reply(message, id) {
  const tag = message.match(/sample-[a-z]+/)?.[0];
  log({kind:"prompt", tag, id, count:++count});
  if (id) {
    send({type:"extension_ui_request", method:"notify", message:"informational"});
    send({type:"extension_ui_request", method:"setStatus", text:"working"});
    if (tag === "sample-confirm") {
      send({type:"extension_ui_request", method:"confirm", id:"approval", message:"Do not approve"});
      return;
    }
    // An unrelated negative acknowledgement must not cancel the current turn.
    send({type:"response", command:"prompt", id:"stale", success:false});
    send({type:"response", command:"prompt", id, success:true, data:{agentInvoked:true}});
  }
  const text = "answer-" + tag;
  send({type:"message_update", assistantMessageEvent:{type:"text_delta", delta:text}});
  send({type:"message_end", message:{role:"assistant", content:[{type:"text", text}], usage:{cost:{total:0.125}}}});
  if (!id) return;
  if (tag === "sample-drop") {
    // A completed message is not a settled turn. Never replay the prompt.
    send({type:"prompt_result", id, status:"completed", sessionSettled:false});
    process.stdin.destroy();
    return;
  }
  send({type:"prompt_result", id, status:"completed", sessionSettled:count !== 1});
  if (count === 1) send({type:"session_settled"});
}
if (flag("--mode") === "rpc") {
  require("node:readline").createInterface({input:process.stdin}).on("line", line => {
    const frame = JSON.parse(line);
    if (frame.type === "prompt") reply(frame.message, frame.id);
    else log({kind:"unexpected", type:frame.type});
  });
} else {
  reply(args.at(-1));
}
`;

function chat(t, lines, reuse = true) {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "agent-omp-reuse-")));
  t.after(() => rmSync(root, { recursive: true, force: true, maxRetries: 5 }));
  const project = join(root, "project");
  const omp = join(root, "blood-omp");
  const receipts = join(root, "receipts.jsonl");
  mkdirSync(project);
  writeFileSync(omp, peer, { mode: 0o700 });
  const result = spawnSync(
    agent,
    [
      "chat",
      project,
      "--engine",
      "omp",
      "--model",
      "fixture/test",
      "--think",
      "high",
      "--budget",
      "2",
      "--network",
      "none",
      "--tools=read,edit",
    ],
    {
      cwd: project,
      encoding: "utf8",
      input: lines.join("\n") + "\n",
      timeout: 20_000,
      killSignal: "SIGKILL",
      env: {
        HOME: root,
        PATH: dirname(process.execPath) + ":/usr/bin:/bin",
        LANG: "C",
        AGENT_CONFIG: join(root, "config"),
        AGENT_STATE: join(root, "state"),
        AGENT_KEYCHAIN: "/usr/bin/false",
        OMP_BIN: omp,
        BLOOD_OMP_OPTIMIZE: "1",
        BLOOD_OMP_REUSE: reuse ? "1" : "0",
        RECEIPTS: receipts,
      },
    },
  );
  assert.ifError(result.error);
  const output = result.stdout + result.stderr;
  assert.equal(result.status, 0, output);
  const rows = readFileSync(receipts, "utf8").trim().split("\n").map(JSON.parse);
  assert.ok(!rows.some((r) => r.kind === "unexpected"), "must never auto-answer an RPC dialog");
  const starts = rows.filter((r) => r.kind === "start");
  const prompts = rows.filter((r) => r.kind === "prompt");
  for (const r of starts) {
    assert.equal(r.server, "agent");
    assert.equal(r.model, "fixture/test");
    assert.ok(r.isolated);
    assert.throws(
      () => process.kill(r.pid, 0),
      { code: "ESRCH" },
      "OMP should be reaped on chat exit",
    );
  }
  return { starts, prompts, output };
}

test("chat keeps one RPC child warm, resets on effort and /new, and carries the remaining cap", (t) => {
  const { starts, prompts, output } = chat(t, [
    "sample-first",
    "sample-second",
    "/think low",
    "sample-third",
    "/new",
    "sample-fourth",
  ]);
  assert.deepEqual(
    starts.map((r) => [r.mode, r.print, r.resume, r.effort]),
    [
      ["rpc", false, false, "high"],
      ["rpc", false, true, "low"],
      ["rpc", false, false, "low"],
    ],
  );
  assert.equal(Number(starts[0].cap), 2);
  assert.equal(Number(starts[1].cap), 1.75);
  assert.deepEqual(
    prompts.map((r) => r.pid),
    [starts[0].pid, starts[0].pid, starts[1].pid, starts[2].pid],
  );
  assert.deepEqual(
    prompts.map((r) => r.count),
    [1, 2, 1, 1],
  );
  assert.equal(new Set(prompts.map((r) => r.id)).size, 4);
  assert.ok(prompts.every((r) => r.id));
  assert.deepEqual(output.match(/answer-sample-[a-z]+/g), [
    "answer-sample-first",
    "answer-sample-second",
    "answer-sample-third",
    "answer-sample-fourth",
  ]);
});

test("disabling reuse keeps the guarded print and continue path", (t) => {
  const { starts, prompts } = chat(t, ["sample-first", "sample-second"], false);
  assert.deepEqual(
    starts.map((r) => [r.mode, r.print, r.resume]),
    [
      ["json", true, false],
      ["json", true, true],
    ],
  );
  assert.deepEqual(
    prompts.map((r) => r.tag),
    ["sample-first", "sample-second"],
  );
});

test("a disconnect before settlement is surfaced without resending the prompt", (t) => {
  const { prompts, output } = chat(t, ["sample-drop"]);
  assert.deepEqual(
    prompts.map((r) => r.tag),
    ["sample-drop"],
  );
  assert.match(output, /disconnected before the turn settled/);
});

test("interactive requests end the turn without accepting input on the user's behalf", (t) => {
  const { prompts, output } = chat(t, ["sample-confirm"]);
  assert.deepEqual(
    prompts.map((r) => r.tag),
    ["sample-confirm"],
  );
  assert.match(output, /requested interactive input/);
});
