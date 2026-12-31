// How long the four things take that a program for E2B leans on: the API, MCP over
// a sandbox's port, pause and resume, and egress with rules. Run by try.sh, over the
// stand-in: this is the server's own share, without the start of a real machine.
//
//   MV_RESUME_MS=0 standin/try.sh shape-bench.mjs
import assert from "node:assert/strict";
import { execSync } from "node:child_process";
import { appendFileSync, readFileSync, writeFileSync } from "node:fs";
import { Sandbox } from "e2b";
import { origin } from "./sdk-origin.mjs";

const base = process.env.E2B_API_URL;
const key = { "X-API-KEY": process.env.E2B_API_KEY };
const rows = {};
const mid = (all, at = 0.5) =>
  [...all].sort((a, b) => a - b)[Math.min(all.length - 1, Math.floor(all.length * at))];
/** Times `work` `n` times, after one that does not count. */
async function time(name, n, work) {
  await work(-1);
  const all = [];
  for (let k = 0; k < n; k += 1) {
    const from = performance.now();
    await work(k);
    all.push(performance.now() - from);
  }
  rows[name] = { ms: +mid(all).toFixed(2), p95: +mid(all, 0.95).toFixed(2), n };
  console.log(`${name.padEnd(44)} ${rows[name].ms} ms, 95% ${rows[name].p95}`);
}
const get = async (path) => {
  const r = await fetch(`${base}${path}`, { headers: key });
  const text = await r.text();
  assert.equal(r.status, 200, `${path}: ${text}`);
  return JSON.parse(text);
};

const upstream = await origin(execSync("hostname -I").toString().split(" ")[0], {
  key: readFileSync("/tmp/upstream.key"),
  cert: readFileSync("/tmp/upstream.crt"),
});
const made = [];
const create = async (more = {}) => {
  const b = await Sandbox.create("base", { timeoutMs: 600_000, ...more });
  made.push(b);
  return b;
};
try {
  // The API -----------------------------------------------------------------------
  await time("api: create", 10, () => create());
  const box = made[0];
  await time("api: get", 100, () => get(`/sandboxes/${box.sandboxId}`));
  await time("api: list, 11 sandboxes", 50, () => get("/v2/sandboxes?limit=100"));
  await time("api: run `true`", 50, () => box.commands.run("true"));
  await time("api: write and read 1 KiB", 50, async () => {
    await box.files.write("/tmp/bench.txt", "x".repeat(1024));
    await box.files.read("/tmp/bench.txt");
  });
  const big = "x".repeat(16 << 20);
  await time("api: write and read 16 MiB", 5, async () => {
    await box.files.write("/tmp/big.txt", big);
    assert.equal((await box.files.read("/tmp/big.txt")).length, big.length);
  });

  // MCP ---------------------------------------------------------------------------
  const tools = await create({ mcp: {} }).catch(() => create());
  await tools.files.write("/tmp/mcp.mjs", MCP());
  await tools.commands.run(`${process.execPath} /tmp/mcp.mjs`, { background: true, timeoutMs: 0 });
  const url = `${base}/mcp`;
  const lead = { ...key, "E2b-Sandbox-Id": tools.sandboxId, "E2b-Sandbox-Port": "50005" };
  const ask = (method, params = {}, more = {}) =>
    fetch(url, {
      method: "POST",
      headers: {
        ...lead,
        "Content-Type": "application/json",
        Accept: "application/json, text/event-stream",
        ...more,
      },
      body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }),
    });
  for (let k = 0; ; k += 1) {
    if ((await ask("ping")).status === 200) break;
    assert.ok(k < 50, "the MCP server never answered");
    await new Promise((r) => setTimeout(r, 100));
  }
  await time("mcp: tools/call", 100, async () => {
    const r = await (await ask("tools/call", { name: "echo", arguments: { text: "hi" } })).json();
    assert.equal(r.result.content[0].text, "hi");
  });
  await time("mcp: first event of a stream", 20, async () => {
    const r = await ask("tools/call", { name: "slow" });
    const reader = r.body.getReader();
    assert.match(new TextDecoder().decode((await reader.read()).value), /progress/);
    await reader.cancel();
  });

  // Pause and resume --------------------------------------------------------------
  const sleeper = await create();
  await sleeper.commands.run("sleep 600", { background: true, timeoutMs: 0 });
  const [pauses, resumes, firsts] = [[], [], []];
  for (let k = 0; k < 8; k += 1) {
    let from = performance.now();
    await sleeper.pause();
    pauses.push(performance.now() - from);
    from = performance.now();
    await Sandbox.connect(sleeper.sandboxId, { timeoutMs: 600_000 });
    resumes.push(performance.now() - from);
    from = performance.now();
    await sleeper.commands.run("true");
    firsts.push(performance.now() - from);
  }
  for (const [name, all] of Object.entries({
    "pause: pause": pauses,
    "pause: resume": resumes,
    "pause: first command after": firsts,
  })) {
    rows[name] = { ms: +mid(all).toFixed(2), p95: +mid(all, 0.95).toFixed(2), n: all.length };
    console.log(`${name.padEnd(44)} ${rows[name].ms} ms, 95% ${rows[name].p95}`);
  }

  // Egress ------------------------------------------------------------------------
  const ruled = await create({
    network: {
      allowOut: ["allowed.test", "headers.test"],
      denyOut: ["0.0.0.0/0"],
      rules: { "headers.test": [{ transform: { headers: { "X-Bench": "yes" } } }] },
    },
  });
  // Many requests in one command, so that what is timed is the egress and not the command.
  const many = async (name, n, words, refused = false) => {
    const all = [];
    for (let k = 0; k < 5; k += 1) {
      const r = await ruled.commands.run(
        `s=$(date +%s%N); for i in $(seq ${n}); do curl -sk -m 10 -o /dev/null ${words} || ${refused ? ":" : "exit 9"}; done; echo $(( ($(date +%s%N) - s) / ${n} ))`,
        { timeoutMs: 120_000 },
      );
      all.push(Number(r.stdout) / 1e6);
    }
    rows[name] = { ms: +mid(all).toFixed(2), p95: +mid(all, 0.95).toFixed(2), n: 5 * n };
    console.log(`${name.padEnd(44)} ${rows[name].ms} ms, worst ${rows[name].p95}`);
  };
  await many("egress: allowed name", 20, "https://allowed.test/headers");
  await many("egress: header rule (TLS opened)", 20, "https://headers.test/headers");
  await many(
    "egress: header rule, by the routes",
    20,
    "--noproxy '*' https://headers.test/headers",
  );
  await many("egress: refused name", 20, "-w '' https://blocked.test/", true);

  // Events, with a long history ---------------------------------------------------
  const line = JSON.stringify((await get("/events/sandboxes?limit=1"))[0]);
  assert.ok(line);
  writeFileSync("/tmp/history.jsonl", "");
  const old = JSON.parse(line);
  let text = "";
  for (let k = 0; k < 50_000; k += 1)
    text += `${JSON.stringify({ ...old, id: `old-${k}`, sandboxId: `sbx${k % 500}` })}\n`;
  appendFileSync("/tmp/history.jsonl", text);
  execSync(
    "sudo sh -c 'cat /tmp/history.jsonl /tmp/mv/events.jsonl > /tmp/mv/e2 && cat /tmp/mv/e2 > /tmp/mv/events.jsonl && rm /tmp/mv/e2'",
  );
  await time("events: latest 10 of 50,000", 20, () => get("/events/sandboxes?limit=10"));
  await time("events: one sandbox's of 50,000", 20, () => get("/events/sandboxes/sbx7?limit=10"));
  await time("api: create, after 50,000 events", 10, () => create());
} finally {
  await Promise.all(made.map((b) => b.kill().catch(() => {})));
  upstream?.close?.();
}
writeFileSync("/tmp/shape.json", JSON.stringify(rows, null, 1));
process.exit(0);

function MCP() {
  return `import { createServer } from "node:http";
createServer(async (q, r) => {
  const m = JSON.parse((await q.setEncoding("utf8").toArray()).join("") || "{}");
  const say = (result) => JSON.stringify({ jsonrpc: "2.0", id: m.id, result });
  if (m.params?.name === "slow") {
    r.writeHead(200, { "Content-Type": "text/event-stream" });
    r.write("event: message\\ndata: {\\"method\\":\\"notifications/progress\\"}\\n\\n");
    setTimeout(() => r.end("data: " + say({ content: [] }) + "\\n\\n"), 3000);
    return;
  }
  r.writeHead(200, { "Content-Type": "application/json" });
  r.end(say({ content: [{ type: "text", text: m.params?.arguments?.text ?? "" }] }));
}).listen(50005, "0.0.0.0");
`;
}
