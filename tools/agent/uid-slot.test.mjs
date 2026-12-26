// Dedicated Linux UID slots. Build agent first: blood build -o agent
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";

const BIN = process.env.AGENT_BIN ?? resolve(import.meta.dirname, "agent");
const CHECKOUT = process.env.CHECKOUT_BIN ?? resolve(import.meta.dirname, "../checkout/checkout");

function lab(t) {
  const root = mkdtempSync(join(homedir(), ".agent-uid-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(join(root, "src"));
  writeFileSync(join(root, "src/greet.txt"), "hello\n");
  const env = {
    ...process.env,
    AGENT_CONFIG: join(root, "config"),
    AGENT_STATE: join(root, "state"),
    CHECKOUT_BIN: CHECKOUT,
    CHECKOUTS_DIR: join(root, "work"),
    CHECKOUTS_STATE: join(root, "checkouts"),
    AGENT_UID_SLOTS: "61010-61012",
  };
  return { root, src: join(root, "src"), env };
}

function runTool(l, command) {
  return spawnSync(
    BIN,
    ["tools", "--root", l.src, "--scratch", join(l.root, "tmp"), "--log", join(l.root, "log")],
    {
      input: `${JSON.stringify({
        jsonrpc: "2.0",
        id: 1,
        method: "tools/call",
        params: { name: "bash", arguments: { command } },
      })}\n`,
      encoding: "utf8",
      env: l.env,
      timeout: 30_000,
    },
  );
}

test(
  "two overlapping tasks take different Linux UID slots",
  { skip: process.platform !== "linux" },
  async (t) => {
    const a = lab(t);
    const b = lab(t);
    b.env.AGENT_STATE = a.env.AGENT_STATE;
    mkdirSync(join(a.root, "tmp"), { recursive: true });
    mkdirSync(join(b.root, "tmp"), { recursive: true });
    const first = spawn(
      BIN,
      ["tools", "--root", a.src, "--scratch", join(a.root, "tmp"), "--log", join(a.root, "log")],
      { env: a.env },
    );
    first.stdin.end(
      `${JSON.stringify({
        jsonrpc: "2.0",
        id: 1,
        method: "tools/call",
        params: { name: "bash", arguments: { command: "id -u; sleep 1" } },
      })}\n`,
    );
    let firstOut = "";
    first.stdout.on("data", (chunk) => {
      firstOut += chunk;
    });
    await new Promise((done) => setTimeout(done, 200));
    const second = runTool(b, "id -u");
    const firstDone = await new Promise((done) => first.on("close", (status) => done(status)));
    assert.equal(firstDone, 0, firstOut);
    assert.equal(second.status, 0, second.stderr + second.stdout);
    first.stdout = { toString: () => firstOut };
    const uid = (text) => {
      const parsed = text
        .trim()
        .split("\n")
        .map((line) => {
          try {
            return JSON.parse(line);
          } catch {
            return null;
          }
        })
        .find(Boolean);
      const body = parsed?.result?.content?.[0]?.text ?? text;
      const match = /(6101[0-2])/.exec(body);
      return match ? match[1] : "";
    };
    const left = uid(firstOut);
    const right = uid(second.stdout);
    assert.match(left, /^6101[0-2]$/);
    assert.match(right, /^6101[0-2]$/);
    assert.notEqual(left, right);
  },
);

test(
  "a confined command reports the task UID and writes as that user inside the sandbox",
  { skip: process.platform !== "linux" },
  (t) => {
    const l = lab(t);
    mkdirSync(join(l.root, "tmp"), { recursive: true });
    const ran = runTool(l, "id -u; echo slot > made");
    assert.equal(ran.status, 0, ran.stderr + ran.stdout);
    assert.match(ran.stdout, /6101[0-2]/);
    assert.equal(readFileSync(join(l.src, "made"), "utf8"), "slot\n");
  },
);
