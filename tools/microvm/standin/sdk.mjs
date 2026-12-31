// The official e2b package against the server over the stand-in (try.sh).
import assert from "node:assert/strict";
import { execFileSync, execSync, spawn, spawnSync } from "node:child_process";
import { createSocket } from "node:dgram";
import { once } from "node:events";
import { readFileSync } from "node:fs";
import { createServer as createPlain } from "node:http";
import { createServer } from "node:https";
import tls from "node:tls";
import net from "node:net";
import { Sandbox, Secret, Volume } from "e2b";
import { origin } from "./sdk-origin.mjs";
import { done, step } from "./steps.mjs";

let box;
// Freeze and thaw are the server's to call: a sandbox's own address does not have them.
const own = (path, headers) => {
  const { "E2b-Sandbox-Id": id, "E2b-Sandbox-Port": _, ...rest } = headers;
  return [`/sandboxes/${id}/envd${path}`, rest];
};

await step("create", async () => {
  box = await Sandbox.create("base", {
    timeoutMs: 300_000,
    metadata: { team: "red" },
    envs: { A: "1" },
  });
});
if (!box) process.exit(1);
// One whose keeper is gone, as after a restart of the computer, and whose time is
// over: the server clears it away within a minute, which the last step looks at.
const lost = await Sandbox.create("base", { timeoutMs: 60_000 });
const lostDir = `${process.env.MICROVM_HOME}/machines/${lost.sandboxId}`;
const lostPid = execFileSync("sudo", ["cat", `${lostDir}/pid`])
  .toString()
  .trim();
execFileSync("sudo", ["kill", "-9", lostPid]);
execFileSync("sudo", [
  "python3",
  "-c",
  'import json, sys; p = sys.argv[1]; d = json.load(open(p)); d["ends"] -= 3600; json.dump(d, open(p, "w"))',
  `${lostDir}/life.json`,
]);
await step("info", async () => {
  const info = await box.getInfo();
  assert.equal(info.metadata.team, "red");
  assert.equal(info.state, "running");
});
await step("list, page by page", async () => {
  const more = await Sandbox.create("base", { timeoutMs: 300_000 });
  const pages = Sandbox.list({ limit: 1 });
  const first = await pages.nextItems();
  assert.equal(first.length, 1);
  assert.ok(pages.hasNext, "no next page");
  const second = await pages.nextItems();
  assert.equal(second.length, 1);
  assert.notEqual(first[0].sandboxId, second[0].sandboxId);
  await more.kill();
});
await step("files and processes answer as envd does", async () => {
  const base = process.env.E2B_API_URL;
  const lead = {
    "X-API-KEY": process.env.E2B_API_KEY,
    "E2b-Sandbox-Id": box.sandboxId,
    "E2b-Sandbox-Port": "49983",
  };
  const file = (path, headers = {}, more = {}) =>
    fetch(`${base}/files?path=${encodeURIComponent(path)}`, {
      ...more,
      headers: { ...lead, "Accept-Encoding": "identity", ...headers },
    });
  const rpc = async (method, body) => {
    const r = await fetch(`${base}/${method}`, {
      method: "POST",
      headers: { ...lead, "Content-Type": "application/json" },
      body: JSON.stringify(body),
    });
    return { status: r.status, ...(await r.json()) };
  };
  // A file of which nothing was said has no `metadata` at all.
  const octets = { "Content-Type": "application/octet-stream" };
  const plain = await (await file("/tmp/bare", octets, { method: "POST", body: "x" })).json();
  assert.equal(plain[0].name, "bare", JSON.stringify(plain));
  assert.ok(!("metadata" in plain[0]), JSON.stringify(plain));
  const { entry } = await rpc("filesystem.Filesystem/Stat", { path: "/tmp/bare" });
  assert.ok(!("metadata" in entry), JSON.stringify(entry));
  // What a header says of a file is kept with it.
  const put = await file(
    "/var/tmp/about/m.txt",
    { "Content-Type": "application/octet-stream", "X-Metadata-Color": "red" },
    { method: "POST", body: "0123456789" },
  );
  assert.equal(put.status, 200, await put.clone().text());
  const [made] = await put.json();
  assert.deepEqual(made.metadata, { color: "red" });
  // A path told of is from the root, with "." and ".." worked out.
  const at = made.path;
  const dir = at.slice(0, -"/m.txt".length);
  const stat = await rpc("filesystem.Filesystem/Stat", { path: `${dir}/../about/./m.txt` });
  assert.equal(stat.entry.path, at, JSON.stringify(stat));
  assert.equal(stat.entry.metadata.color, "red");
  // The whole, a part, one that is not there, and "has it changed".
  const whole = await file(at);
  assert.equal(whole.headers.get("content-type"), "text/plain; charset=utf-8");
  assert.equal(whole.headers.get("accept-ranges"), "bytes");
  assert.equal(whole.headers.get("content-disposition"), 'inline; filename="m.txt"');
  const part = await file(at, { Range: "bytes=2-4" });
  assert.equal(part.status, 206);
  assert.equal(part.headers.get("content-range"), "bytes 2-4/10");
  assert.equal(await part.text(), "234");
  assert.equal(await (await file(at, { Range: "bytes=-3" })).text(), "789");
  const past = await file(at, { Range: "bytes=20-" });
  assert.equal(past.status, 416);
  const changed = whole.headers.get("last-modified");
  assert.match(changed, /^\w{3}, \d\d \w{3} \d{4} \d\d:\d\d:\d\d GMT$/);
  const same = await file(at, { "If-Modified-Since": changed });
  assert.equal(same.status, 304);
  const packed = await file(at, { "Accept-Encoding": "gzip" });
  assert.equal(packed.headers.get("content-encoding"), "gzip");
  assert.equal(await packed.text(), "0123456789");
  const none = await file(at, { "Accept-Encoding": "identity;q=0" });
  assert.equal(none.status, 406);
  const said = async (r, status, message) =>
    assert.deepEqual([r.status, (await r.json()).message], [status, message]);
  await said(await file("/tmp/none"), 404, "path '/tmp/none' does not exist");
  await said(await file(dir), 400, `path '${dir}' is a directory`);
  const post = (type, more = {}, path = "/tmp/x") =>
    file(path, { "Content-Type": type, ...more }, { method: "POST", body: "x" });
  await said(await post("text/plain"), 400, "unsupported content type: text/plain");
  await said(
    await post("application/octet-stream", { "Content-Encoding": "br" }),
    400,
    "unsupported Content-Encoding: br",
  );
  // What envd has no address, method or procedure for.
  const raw = (path, more = {}) => fetch(`${base}${path}`, { headers: lead, ...more });
  await said(await raw("/nothing"), 404, "path /nothing not found");
  await said(await raw("/envs", { method: "POST" }), 405, "method POST not allowed");
  const unknown = await raw("/process.Process/Nothing", { method: "POST" });
  assert.deepEqual(await unknown.json(), {
    code: "not_found",
    message: "unknown procedure Nothing",
  });
  await said(await raw("/process.Process/List"), 405, "connect RPCs require POST");
  const form = await raw("/process.Process/List", {
    method: "POST",
    headers: { ...lead, "Content-Type": "text/plain" },
  });
  assert.deepEqual([form.status, form.headers.get("accept-post")], [415, "application/json"]);
  const variables = await (await raw("/envs")).json();
  assert.equal(variables.E2B_SANDBOX, "true");
  assert.equal(variables.E2B_SANDBOX_ID, box.sandboxId);
  const used = await (await raw("/metrics")).json();
  assert.ok("mem_cache" in used && used.cpu_target === used.cpu_count, JSON.stringify(used));
  // Pieces put together: one may be the destination, and a missing one is named.
  const join = (body) => raw("/files/compose", { method: "POST", body: JSON.stringify(body) });
  await box.files.write("/tmp/c/a", "one ");
  await box.files.write("/tmp/c/b", "two");
  await said(
    await join({ source_paths: ["/tmp/c/none"], destination: "/tmp/c/a" }),
    404,
    "source not found: '/tmp/c/none'",
  );
  await said(
    await join({ source_paths: ["/tmp/c/a"], destination: "/tmp/c" }),
    400,
    "destination '/tmp/c' is a directory",
  );
  const together = await join({ source_paths: ["/tmp/c/a", "/tmp/c/b"], destination: "/tmp/c/a" });
  assert.equal(together.status, 200);
  assert.equal(await box.files.read("/tmp/c/a"), "one two");
  assert.equal(await box.files.exists("/tmp/c/b"), false);
  // The filesystem service's refusals.
  const fs = async (method, body, code, message) => {
    const r = await rpc(`filesystem.Filesystem/${method}`, body);
    assert.deepEqual([r.code, r.message], [code, message], method);
  };
  const about = { path: dir };
  await fs("MakeDir", about, "already_exists", `directory '${dir}' already exists`);
  await fs(
    "MakeDir",
    { path: at },
    "invalid_argument",
    `path '${at}' already exists and is not a directory`,
  );
  await fs("ListDir", { path: at }, "invalid_argument", `path '${at}' is not a directory`);
  await fs("Stat", { path: "/tmp/none" }, "not_found", "path '/tmp/none' does not exist");
  assert.equal((await rpc("filesystem.Filesystem/Remove", { path: "/tmp/none" })).status, 200);
  // Names in order, a folder's own right after it.
  for (const path of ["/tmp/order/b", "/tmp/order/a/z", "/tmp/order/a.txt"]) {
    await box.files.write(path, "x");
  }
  const list = await rpc("filesystem.Filesystem/ListDir", { path: "/tmp/order", depth: 2 });
  assert.deepEqual(
    list.entries.map((e) => e.path.slice("/tmp/order/".length)),
    ["a", "a/z", "a.txt", "b"],
  );
  // The process service's.
  const process_ = async (method, body, code, message) => {
    const r = await rpc(`process.Process/${method}`, body);
    assert.deepEqual([r.code, r.message], [code, message], method);
  };
  const gone = { process: { pid: 999_999 }, signal: "SIGNAL_SIGKILL" };
  await process_("SendSignal", gone, "not_found", "process with pid 999999 not found");
  await process_(
    "SendSignal",
    { process: { tag: "no" }, signal: "SIGNAL_SIGKILL" },
    "not_found",
    "process with tag no not found",
  );
  const sleeper = await box.commands.run("sleep 30", { background: true });
  const it = { process: { pid: sleeper.pid } };
  await process_(
    "SendSignal",
    { ...it, signal: "SIGNAL_SIGHUP" },
    "unimplemented",
    "invalid signal: SIGNAL_SIGHUP",
  );
  await process_("Update", { ...it, pty: { size: {} } }, "internal", "process does not have a pty");
  const killed = assert.rejects(sleeper.wait(), (e) => {
    assert.deepEqual([e.exitCode, e.error], [-1, "signal: killed"]);
    return true;
  });
  await sleeper.kill();
  await killed;
  await assert.rejects(
    box.commands.run("true", { cwd: "/no/such" }),
    /cwd '\/no\/such' does not exist/,
  );
  // A streamed call says what went wrong in its last message.
  const stream = async (method, body, headers = {}) => {
    const message = Buffer.from(JSON.stringify(body));
    const head = Buffer.alloc(5);
    head.writeUInt32BE(message.length, 1);
    const r = await fetch(`${base}/process.Process/${method}`, {
      method: "POST",
      headers: { ...lead, "Content-Type": "application/connect+json", ...headers },
      body: Buffer.concat([head, message]),
    });
    let left = Buffer.from(await r.arrayBuffer());
    const all = [];
    while (left.length >= 5) {
      const n = left.readUInt32BE(1);
      all.push(JSON.parse(left.subarray(5, 5 + n)));
      left = left.subarray(5 + n);
    }
    return all;
  };
  const ended = async (...call) => (await stream(...call)).at(-1).error;
  assert.deepEqual(await ended("Start", { process: { cmd: "no-such-program" } }), {
    code: "not_found",
    message: "error starting process 'no-such-program': No such file or directory (os error 2)",
  });
  assert.deepEqual(await ended("Start", { process: { cmd: "/etc/hostname" } }), {
    code: "permission_denied",
    message: "error starting process '/etc/hostname': Permission denied (os error 13)",
  });
  // Time runs out: what was started is stopped, what was only joined goes on.
  const late = { code: "deadline_exceeded", message: "the operation timed out" };
  const nap = { process: { cmd: "sleep", args: ["31"] } };
  assert.deepEqual(await ended("Start", nap, { "Connect-Timeout-Ms": "500" }), late);
  const running = async () => (await box.commands.list()).filter((p) => p.args.at(-1) === "31");
  await new Promise((r) => setTimeout(r, 300));
  assert.equal((await running()).length, 0);
  const stays = await box.commands.run("sleep 30", { background: true });
  const joined = { process: { pid: stays.pid } };
  assert.deepEqual(await ended("Connect", joined, { "Connect-Timeout-Ms": "500" }), late);
  assert.ok((await box.commands.list()).some((p) => p.pid === stays.pid));
  await stays.kill();
  // A terminal has no input of its own to close.
  const term = await box.pty.create({ cols: 80, rows: 24, onData: () => {} });
  await process_(
    "CloseStdin",
    { process: { pid: term.pid } },
    "unknown",
    "cannot close stdin for a pty process; send Ctrl+D (0x04) instead",
  );
  await term.kill();
  // Who a command is, and one whom the disk does not know.
  const who = await box.commands.run('echo "$USER $LOGNAME $SHELL"', { user: "root" });
  assert.match(who.stdout, /^root root \/\S+\n$/);
  const nobody = `Basic ${Buffer.from("nosuchone:").toString("base64")}`;
  assert.deepEqual(
    await ended("Start", { process: { cmd: "/bin/sh" } }, { Authorization: nobody }),
    { code: "unauthenticated", message: "invalid username: 'nosuchone'" },
  );
  await said(await file("/tmp/x", { Authorization: nobody }), 401, "invalid username: 'nosuchone'");
  // Why an address does not open a file.
  const bare = { "E2b-Sandbox-Id": box.sandboxId, "E2b-Sandbox-Port": "49983" };
  const opened = (query, headers = {}) =>
    fetch(`${base}/files?path=%2Ftmp%2Fx&${query}`, { headers: { ...bare, ...headers } });
  await said(await opened(""), 401, "missing signature query parameter");
  await said(await opened("signature=v1_no"), 401, "invalid signature");
  await said(
    await opened("signature=v1_no&signature_expiration=soon"),
    401,
    "invalid signature expiration",
  );
  await said(
    await opened("", { "X-Access-Token": "no" }),
    401,
    "access token present in header but does not match",
  );
});
await step("a sandbox's own address answers as E2B's proxy does", async () => {
  const base = process.env.E2B_API_URL;
  const at = (id, port, path = "/", headers = {}, more = {}) =>
    fetch(`${base}${path}`, {
      ...more,
      headers: { "E2b-Sandbox-Id": id, "E2b-Sandbox-Port": `${port}`, ...headers },
    });
  const answered = async (r, status, body) =>
    assert.deepEqual([r.status, await r.json()], [status, body]);
  const id = box.sandboxId;
  // A port is private unless the sandbox was made public: the key opens it.
  await answered(await at(id, 8999, "/", { "X-API-KEY": process.env.E2B_API_KEY }), 502, {
    sandboxId: id,
    message: "The sandbox is running but port is not open",
    port: 8999,
    code: 502,
  });
  await answered(await at("nothere", 8999), 502, {
    sandboxId: "nothere",
    message: "The sandbox was not found",
    code: 502,
  });
  const bad = await at(id, 70_000);
  assert.deepEqual([bad.status, await bad.text()], [400, "Invalid sandbox port\n"]);
  for (const path of ["/init", "/x/../freeze", "/%69nit"]) {
    const r = await at(
      id,
      49983,
      path,
      { "X-API-KEY": process.env.E2B_API_KEY },
      { method: "POST" },
    );
    assert.equal(r.status, 404, path);
    assert.match((await r.json()).message, /reserved for the E2B control plane/);
  }
  // A page of any site may ask, and may read what comes back.
  const page = { Origin: "https://app.example", "Sec-Fetch-Mode": "cors" };
  const health = await at(id, 49983, "/health", page);
  assert.equal(health.status, 204);
  assert.equal(health.headers.get("access-control-allow-origin"), "*");
  const first = await at(
    id,
    49983,
    "/files",
    {
      ...page,
      "Access-Control-Request-Method": "POST",
      "Access-Control-Request-Headers": "x-mine",
    },
    { method: "OPTIONS" },
  );
  assert.equal(first.status, 204);
  assert.match(first.headers.get("access-control-allow-headers"), /x-access-token.*, x-mine$/);
  // A person in a browser gets a page. (`fetch` says it is a script.)
  const { get } = await import("node:http");
  const seen = await new Promise((yes, no) => {
    const headers = {
      "E2b-Sandbox-Id": "nothere",
      "E2b-Sandbox-Port": "80",
      "User-Agent": "Mozilla/5.0",
      Accept: "text/html",
    };
    get(base, { headers }, (r) => (r.resume(), yes(r))).on("error", no);
  });
  assert.equal(seen.headers["content-type"], "text/html; charset=utf-8");
  // A private sandbox says what it wants.
  const closed = await Sandbox.create("base", {
    timeoutMs: 60_000,
    network: { allowPublicTraffic: false },
  });
  const told = "Sandbox is secured with traffic access token. ";
  await answered(await at(closed.sandboxId, 80), 403, {
    sandboxId: closed.sandboxId,
    message: `${told}Token header 'e2b-traffic-access-token' is missing`,
    code: 403,
  });
  await answered(await at(closed.sandboxId, 80, "/", { "e2b-traffic-access-token": "no" }), 403, {
    sandboxId: closed.sandboxId,
    message: `${told}Provided token in header 'e2b-traffic-access-token' is invalid`,
    code: 403,
  });
  await closed.kill();
});
await step("run a command", async () => {
  const r = await box.commands.run("echo $A-$((1+1)); echo no >&2");
  assert.equal(r.stdout, "1-2\n");
  assert.equal(r.stderr, "no\n");
});
await step("an exit code", async () => {
  await assert.rejects(box.commands.run("exit 3"), /exit status 3/);
});
await step("more than 63 commands at once", async () => {
  const many = await Promise.all(
    Array.from({ length: 80 }, () => box.commands.run("sleep 47", { background: true })),
  );
  const there = (await box.commands.list()).filter((p) => p.args.join(" ").includes("sleep 47"));
  assert.equal(new Set(there.map((p) => p.pid)).size, 80);
  assert.ok((await Promise.all(many.map((c) => box.commands.kill(c.pid)))).every(Boolean));
});
const LISTENS_TO = `
import { Sandbox } from "e2b";
const box = await Sandbox.connect(process.argv[1]);
const start = () => box.commands.run("sleep 300", { background: true });
const all = await Promise.all(Array.from({ length: 102 }, start));
console.log(JSON.stringify(all.map((command) => command.pid)));
`;
await step("one command more than the wire can name waits its turn", async () => {
  // A machine names a command in one byte, and 253 names are for commands; the
  // egress proxy holds one here. The client holds 200 requests open at most, so
  // another program listens to the rest.
  const full = await Promise.all(
    Array.from({ length: 150 }, () => box.commands.run("sleep 300", { background: true })),
  );
  const other = spawn(process.execPath, ["--input-type=module", "-e", LISTENS_TO, box.sandboxId], {
    stdio: ["ignore", "pipe", "inherit"],
  });
  const [said] = await once(other.stdout, "data");
  full.push(...JSON.parse(said).map((pid) => ({ pid })));
  let ran = false;
  const more = box.commands.run("echo waited").then((r) => ((ran = true), r.stdout));
  await new Promise((done) => setTimeout(done, 1500));
  assert.equal(ran, false, "it ran beside 252");
  assert.ok(await box.commands.kill(full[0].pid));
  assert.equal(await more, "waited\n");
  assert.ok((await Promise.all(full.slice(1).map((c) => box.commands.kill(c.pid)))).every(Boolean));
});
await step("background, list, input, kill", async () => {
  const cat = await box.commands.run("cat", { background: true, stdin: true });
  assert.ok((await box.commands.list()).some((p) => p.pid === cat.pid));
  await box.commands.sendStdin(cat.pid, "over\n");
  await box.commands.closeStdin(cat.pid);
  assert.equal((await cat.wait()).stdout, "over\n");
  const nap = await box.commands.run("sleep 30", { background: true });
  assert.ok(await box.commands.kill(nap.pid));
  // The number of a process is its own, as envd has it.
  const me = await box.commands.run("echo $$; sleep 5", { background: true });
  for (let i = 0; i < 100 && !me.stdout.includes("\n"); i++)
    await new Promise((r) => setTimeout(r, 50));
  assert.equal(Number(me.stdout.trim()), me.pid);
  await box.commands.kill(me.pid);
  // One that has ended can still be joined for a while, and is not listed or signalled.
  const brief = await box.commands.run("exit 3", { background: true });
  await assert.rejects(brief.wait(), (e) => e.exitCode === 3);
  const joined = await box.commands.connect(brief.pid);
  await assert.rejects(joined.wait(), (e) => e.exitCode === 3);
  assert.ok(!(await box.commands.list()).some((p) => p.pid === brief.pid));
  assert.equal(await box.commands.kill(brief.pid), false);
});
await step("a terminal", async () => {
  let seen = "";
  const t = await box.pty.create({
    cols: 80,
    rows: 24,
    onData: (d) => (seen += new TextDecoder().decode(d)),
  });
  await box.pty.sendInput(t.pid, new TextEncoder().encode("echo te''rm\nexit\n"));
  await t.wait();
  assert.match(seen, /term/);
});
await step("files", async () => {
  await box.files.write("/tmp/d/a.txt", "hello");
  assert.equal(await box.files.read("/tmp/d/a.txt"), "hello");
  await box.files.makeDir("/tmp/d/sub");
  assert.deepEqual((await box.files.list("/tmp/d")).map((e) => e.name).sort(), ["a.txt", "sub"]);
  await box.files.rename("/tmp/d/a.txt", "/tmp/d/b.txt");
  assert.equal((await box.files.getInfo("/tmp/d/b.txt")).size, 5);
  await box.files.remove("/tmp/d/b.txt");
  assert.equal(await box.files.exists("/tmp/d/b.txt"), false);
});
await step("many files at once", async () => {
  await box.files.write([
    { path: "/tmp/many/1", data: "one" },
    { path: "/tmp/many/2", data: "two" },
  ]);
  assert.equal(await box.files.read("/tmp/many/2"), "two");
});
await step("files, gzip", async () => {
  await box.files.write("/tmp/z", "z".repeat(100_000), { gzip: true });
  assert.equal((await box.files.read("/tmp/z", { gzip: true })).length, 100_000);
});
await step("watch", async () => {
  await box.files.makeDir("/tmp/w");
  const seen = [];
  const watch = await box.files.watchDir("/tmp/w", (e) => seen.push(e.name));
  await box.files.write("/tmp/w/new", "x");
  for (let i = 0; i < 50 && !seen.includes("new"); i++)
    await new Promise((r) => setTimeout(r, 100));
  await watch.stop();
  assert.ok(seen.includes("new"));
});
await step("signed addresses", async () => {
  await box.files.write("/tmp/signed", "s");
  const url = await box.downloadUrl("/tmp/signed", { useSignatureExpiration: 60_000 });
  assert.equal(await (await fetch(url)).text(), "s");
});
await step("timeout and metrics", async () => {
  await box.setTimeout(120_000);
  assert.ok(Array.isArray(await box.getMetrics()));
});
await step("pause and connect", async () => {
  await box.pause();
  assert.equal((await box.getInfo()).state, "paused");
  await Sandbox.connect(box.sandboxId);
  assert.equal((await box.commands.run("echo back")).stdout, "back\n");
});
await step("a pause or snapshot does not wait for open ports and watches", async () => {
  const other = await Sandbox.create("base", { timeoutMs: 300_000 });
  try {
    await other.files.write(
      "/tmp/hold.py",
      `import http.server,os,time
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(s):
        s.send_response(200); s.end_headers(); s.wfile.write(b"first "); s.wfile.flush()
        while s.path == "/hold" and not os.path.exists("/tmp/go-on-${other.sandboxId}"): time.sleep(.05)
        s.wfile.write(b"last")
    def log_message(*a): pass
http.server.ThreadingHTTPServer(("127.0.0.1", 8123), H).serve_forever()
`,
    );
    await other.commands.run("python3 /tmp/hold.py", { background: true });
    const ask = (path) =>
      fetch(`${process.env.E2B_SANDBOX_URL}${path}`, {
        headers: {
          "E2b-Sandbox-Id": other.sandboxId,
          "E2b-Sandbox-Port": "8123",
          "e2b-traffic-access-token": other.trafficAccessToken ?? "",
        },
        signal: AbortSignal.timeout(20_000),
      });
    const until = Date.now() + 10_000;
    while ((await ask("/")).status !== 200 && Date.now() < until);
    await other.files.makeDir("/tmp/watched");
    await other.files.watchDir("/tmp/watched", () => {}, { onExit: () => {} });
    const held = await ask("/hold");
    assert.equal(held.status, 200);
    // A snapshot leaves the line as it is.
    const kept = await other.createSnapshot();
    await other.files.write(`/tmp/go-on-${other.sandboxId}`, "");
    assert.equal(await held.text(), "first last");
    await other.files.remove(`/tmp/go-on-${other.sandboxId}`);
    await Sandbox.deleteSnapshot(kept.snapshotId);
    const cut = (await ask("/hold")).text().catch(() => "cut");
    await other.pause();
    assert.notEqual(await cut, "first last");
    await Sandbox.connect(other.sandboxId);
    // The stand-in keeps no memory, so the server in it is started anew.
    await other.commands.run("python3 /tmp/hold.py", { background: true });
    const again = Date.now() + 10_000;
    while ((await ask("/")).status !== 200 && Date.now() < again);
    assert.equal(await (await ask("/")).text(), "first last");
  } finally {
    await other.kill();
  }
});
await step("a create that fails leaves nothing that runs", async () => {
  const before = (await Sandbox.list().nextItems()).length;
  const broken = `${process.env.MICROVM_HOME}/images/base/service.json`;
  execFileSync("sudo", ["mkdir", broken]);
  try {
    await assert.rejects(Sandbox.create("base", { timeoutMs: 60_000 }));
  } finally {
    execFileSync("sudo", ["rmdir", broken]);
  }
  assert.equal((await Sandbox.list().nextItems()).length, before);
});
await step("traffic does not wake more sandboxes than the team may have", async () => {
  const team = { apiKey: process.env.TEAM_KEY };
  const first = await Sandbox.create("base", {
    ...team,
    timeoutMs: 60_000,
    lifecycle: { onTimeout: "pause", autoResume: true },
  });
  await first.pause();
  const second = await Sandbox.create("base", { ...team, timeoutMs: 60_000 });
  await assert.rejects(first.commands.run("true"));
  assert.equal((await first.getInfo()).state, "paused");
  await second.kill();
  assert.equal((await first.commands.run("echo woken")).stdout, "woken\n");
  await first.kill();
});
await step("requests that meet a sandbox while it wakes", async () => {
  const other = await Sandbox.create("base", { timeoutMs: 300_000 });
  const api = (method, path) =>
    fetch(`${process.env.E2B_API_URL}/sandboxes/${other.sandboxId}${path}`, {
      method,
      headers: { "X-API-KEY": process.env.E2B_API_KEY },
      body: method === "POST" ? JSON.stringify({ timeout: 60 }) : undefined,
    }).then(async (r) => [r.status, await r.text()]);
  await other.pause();
  // Two at once: one wakes it, the other finds it awake.
  const both = await Promise.all([api("POST", "/connect"), api("POST", "/connect")]);
  // One of them woke it, and the other found it awake.
  assert.deepEqual(both.map(([status]) => status).sort(), [200, 201], JSON.stringify(both));
  await other.pause();
  const waking = api("POST", "/resume");
  await new Promise((r) => setTimeout(r, 300));
  const stopped = await api("DELETE", "");
  const woke = await waking;
  assert.equal(woke[0], 201, JSON.stringify(woke));
  assert.equal(stopped[0], 204, JSON.stringify(stopped));
});
const insideAddress = execSync("hostname -I").toString().split(" ")[0];
assert.equal(net.isIPv4(insideAddress), true);
const certificate = {
  key: readFileSync("/tmp/upstream.key"),
  cert: readFileSync("/tmp/upstream.crt"),
};
const target = await origin(insideAddress, certificate);
// What a program in a sandbox gets from an address, through its proxy.
const status = async (sandbox, address) =>
  (
    await sandbox.commands.run(
      `curl --cacert /tmp/upstream.crt -s -m 15 -o /dev/null -w '%{http_code} %{http_connect}' ${address} || true`,
    )
  ).stdout;
await step("secrets", async () => {
  await Secret.create("api-token", "v1");
  const info = await Secret.getInfo("api-token");
  assert.equal(info.name, "api-token");
  await Secret.update("api-token", "made-up-v2");
  assert.ok((await Secret.list().nextItems()).some((s) => s.name === "api-token"));
});
await step("network rules, a change of them, and a secret added on the way out", async () => {
  const ruled = await Sandbox.create("base", {
    timeoutMs: 300_000,
    network: {
      allowOut: ["allowed.test", "headers.test"],
      denyOut: ["0.0.0.0/0"],
      rules: {
        "headers.test": [
          { transform: { headers: { "x-token": "Bearer ${e2b.secrets.api-token}" } } },
        ],
      },
    },
  });
  try {
    assert.equal(await status(ruled, "https://allowed.test"), "200 200");
    // As on E2B, a name opens ports 80 and 443 only.
    assert.equal(await status(ruled, `http://allowed.test:${target.http}`), "403 000");
    assert.equal(await status(ruled, "https://blocked.test"), "000 403");
    // A name that is not allowed is not looked up: one that nobody has gets the
    // same answer.
    assert.equal(await status(ruled, "https://no-such-name.test"), "000 403");
    // A private address stays shut.
    assert.equal(await status(ruled, "http://10.0.0.1/"), "403 000");
    const echo = await ruled.commands.run("curl -s -m 20 http://headers.test/headers");
    assert.equal(JSON.parse(echo.stdout).headers["x-token"], "Bearer made-up-v2");
    assert.deepEqual((await ruled.getInfo()).network.allowOut, ["allowed.test", "headers.test"]);
    await ruled.updateNetwork({});
    assert.equal(await status(ruled, "https://blocked.test"), "200 200");
    await ruled.updateNetwork({ denyOut: ["0.0.0.0/0"] });
    // As vibemon: a change that does not say leaves nothing said.
    assert.equal((await ruled.getInfo()).allowInternetAccess, undefined);
    assert.equal(await status(ruled, "https://allowed.test"), "000 403");
  } finally {
    await ruled.kill();
  }
  // One made without rules has the internet, not this computer's networks, and
  // takes rules later.
  assert.equal(await status(box, "https://allowed.test"), "200 200");
  for (const inside of [
    "http://127.0.0.1:4999/health",
    "http://192.168.0.1/",
    "http://169.254.169.254/",
  ]) {
    const got = await box.commands.run(
      `curl -s -m 10 --noproxy '' -o /dev/null -w '%{http_code}' ${inside}`,
    );
    assert.equal(got.stdout, "403", inside);
  }
  // A program that ignores the proxy goes out by the routes, under the same
  // rules. Its names are looked up on the way.
  const direct = (url) => status(box, `--noproxy '*' ${url}`);
  assert.equal(await direct("https://allowed.test"), "200 000");
  assert.match(await direct(`https://${insideAddress}`), /^(200|301) 000$/);
  assert.equal(await direct("http://192.168.0.1/"), "000 000");
  assert.equal(await direct("http://10.0.0.1/"), "000 000");
  // A name of this computer is not found.
  const local = await box.commands.run("getent ahostsv4 localhost.localdomain.test || echo none");
  assert.equal(local.stdout, "none\n");
  const direct_dns = await box.commands.run(
    "python3 -c \"import socket; print(socket.gethostbyname('allowed.test'))\"; grep nameserver /etc/resolv.conf",
  );
  assert.match(direct_dns.stdout, /^\d+\.\d+\.\d+\.\d+\nnameserver 198\.18\.0\.2\n$/);
  await box.updateNetwork({ denyOut: ["0.0.0.0/0"] });
  assert.equal(await status(box, "https://allowed.test"), "000 403");
  assert.equal(await direct("https://allowed.test"), "000 000");
  assert.equal(await direct(`https://${insideAddress}`), "000 000");
  // All shut but a name: that one is looked up and reached, and no other.
  await box.updateNetwork({ denyOut: ["0.0.0.0/0"], allowOut: ["allowed.test"] });
  assert.equal(await direct("https://allowed.test"), "200 000");
  assert.equal(await direct("https://blocked.test"), "000 000");
  // Nor does an allowed name lead to another host at the same address.
  const web = createPlain((req, res) => res.end(req.headers.host));
  await once(web.listen(80, insideAddress), "listening");
  try {
    const posing = "--connect-to blocked.test:443:allowed.test:443 https://blocked.test";
    assert.equal(await status(box, posing), "000 200");
    assert.equal(await direct(posing), "000 000");
    assert.equal(await direct("http://allowed.test/"), "200 000");
    assert.equal(await direct("-H 'Host: blocked.test' http://allowed.test/"), "000 000");
    const said = await box.commands.run(
      "curl -s -m 15 -H 'Host: blocked.test' http://allowed.test/",
    );
    assert.equal(said.stdout, "allowed.test");
  } finally {
    web.closeAllConnections();
    web.close();
  }
  await box.updateNetwork({});
  assert.ok(await Secret.destroy("api-token"));
});
await step("UDP and pings go out both ways, where the rules allow them", async () => {
  // This computer's own address, which try.sh lets sandboxes reach.
  const inside = execSync("hostname -I").toString().split(" ")[0];
  const echo = createSocket("udp4");
  echo.on("message", (m, from) => echo.send(`re:${m}`, from.port, from.address));
  await new Promise((up) => echo.bind(0, up));
  const script = `
import socket, struct
to = ("${inside}", ${echo.address().port})
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
s.settimeout(3)
try:
    for word in (b"one", b"two", b"x" * 20000):
        s.sendto(word, to)
        back, frm = s.recvfrom(65535)
        assert frm == to and back == b"re:" + word, (frm, back[:20])
    print("udp ok")
except TimeoutError:
    print("udp silent")
r = socket.socket(socket.AF_INET, socket.SOCK_RAW, socket.IPPROTO_ICMP)
r.settimeout(3)
data = b"ping-data"
def summed(b):
    b += bytes(len(b) % 2)
    n = sum(struct.unpack("!%dH" % (len(b) // 2), b))
    n = (n >> 16) + (n & 0xffff)
    return ~(n + (n >> 16)) & 0xffff
ask = struct.pack("!BBHHH", 8, 0, 0, 0x1234, 7) + data
r.sendto(ask[:2] + struct.pack("!H", summed(ask)) + ask[4:], (to[0], 0))
try:
    while True:
        got = r.recv(1500)
        got = got[(got[0] & 15) * 4:]
        if got[0] == 0:
            assert struct.unpack("!HH", got[4:8]) == (0x1234, 7) and got[8:] == data, got
            assert summed(got) == 0, "checksum"
            break
    print("ping ok")
except TimeoutError:
    print("ping silent")
`;
  const tried = async (network) => {
    const one = await Sandbox.create("base", { timeoutMs: 60_000, network });
    try {
      await one.files.write("/tmp/datagrams.py", script);
      return (await one.commands.run("python3 /tmp/datagrams.py", { user: "root" })).stdout;
    } finally {
      await one.kill();
    }
  };
  try {
    assert.equal(await tried({ denyOut: ["1.1.1.1/32"] }), "udp ok\nping ok\n");
    assert.equal(await tried({ denyOut: ["0.0.0.0/0"] }), "udp silent\nping silent\n");
    assert.equal(
      await tried({ denyOut: ["0.0.0.0/0"], allowOut: [`${inside}/32`] }),
      "udp ok\nping ok\n",
    );
  } finally {
    echo.close();
  }
});
await target.close();
await step("header rules go with every request, and bodies stream both ways", async () => {
  let connections = 0;
  let held;
  const server = createServer(
    { key: readFileSync("/tmp/upstream.key"), cert: readFileSync("/tmp/upstream.crt") },
    (req, res) => {
      if (req.url === "/count") {
        let n = 0;
        req.on("data", (d) => (n += d.length));
        req.on("end", () => res.end(`${n} ${req.headers["x-token"]}`));
      } else if (req.url === "/slow") {
        // The rest is held back until the sandbox has the first line.
        held = res;
        res.write("first\n");
      } else res.end(`${req.headers["x-token"]} ${req.headers.host}\n`);
    },
  );
  server.on("secureConnection", () => connections++);
  await new Promise((up) => server.listen(443, up));
  const one = await Sandbox.create("base", {
    timeoutMs: 120_000,
    network: {
      allowOut: ["upstream.test"],
      denyOut: ["0.0.0.0/0"],
      rules: { "upstream.test": [{ transform: { headers: { "x-token": "added" } } }] },
    },
  });
  const run = async (command, opts) => (await one.commands.run(command, opts)).stdout;
  try {
    const two = await run(
      "curl -sS -m 20 -H 'x-token: mine' -w '%{num_connects}\\n' https://upstream.test/a https://upstream.test/b",
    );
    assert.equal(two, "added upstream.test\n1\nadded upstream.test\n0\n");
    assert.equal(connections, 1, "one connection to the host for both");
    // Asked with http://, it still goes out over HTTPS.
    assert.equal(await run("curl -sS -m 20 http://upstream.test/a"), "added upstream.test\n");
    await run("head -c 9437184 /dev/zero >/tmp/nine");
    for (const how of ["--data-binary @/tmp/nine", "-T - </tmp/nine -X POST"]) {
      const said = await run(`curl -sS -m 60 https://upstream.test/count ${how}`);
      assert.equal(said, "9437184 added", how);
    }
    let came = "";
    await one.commands.run("curl -sSN -m 20 https://upstream.test/slow", {
      onStdout: (d) => {
        came += d;
        if (came === "first\n") held.end("second\n");
      },
    });
    assert.equal(came, "first\nsecond\n");
    assert.equal(
      await run("curl -sS -m 20 -I https://upstream.test/a -o /dev/null -w '%{http_code}'"),
      "200",
    );
  } finally {
    await one.kill();
    server.closeAllConnections();
    server.close();
  }
});
const socksTarget = await origin(insideAddress, certificate);
await step("a connection that is still holds up no other, and loses nothing", async () => {
  const size = 8 << 20;
  const held = [];
  let took = 0;
  const quiet = (s) => s.on("error", () => {});
  // One that takes nothing until it is told to, and one that only sends.
  const taker = net.createServer({ pauseOnConnect: true }, (s) => held.push(quiet(s)));
  const giver = net.createServer((s) => quiet(s).end(Buffer.alloc(size, "x")));
  for (const s of [taker, giver]) await once(s.listen(0, insideAddress), "listening");
  const go = `/tmp/go-${process.pid}`;
  const connect = (server) => `import os,socket,time
s=socket.create_connection(("127.0.0.1",3128))
s.sendall(b"CONNECT allowed.test:${server.address().port} HTTP/1.1\\r\\n\\r\\n")
`;
  const other = async (what) => {
    // Until the still one has filled all that is between.
    await new Promise((done) => setTimeout(done, 500));
    const began = performance.now();
    assert.equal(await status(box, "https://allowed.test"), "200 200", what);
    assert.ok(performance.now() - began < 3_000, what);
  };
  try {
    await box.files.write(
      "/tmp/push.py",
      `${connect(taker)}s.recv(99)\ns.sendall(b"y"*${size})\ns.close()\n`,
    );
    const push = await box.commands.run("python3 /tmp/push.py", { background: true });
    await other("beside a server that takes nothing");
    held[0].on("data", (d) => (took += d.length));
    const end = once(held[0], "close");
    held[0].resume();
    await push.wait();
    await end;
    assert.equal(took, size);
    await box.files.write(
      "/tmp/pull.py",
      `${connect(giver)}n=0
while not os.path.exists("${go}"): time.sleep(.05)
while True:
    d=s.recv(65536)
    if not d: break
    n+=d.count(b"x")
print(n)
`,
    );
    const pull = await box.commands.run("python3 /tmp/pull.py", { background: true });
    await other("beside a program that takes nothing");
    await box.files.write(go, "");
    assert.equal((await pull.wait()).stdout, `${size}\n`);
    // Nor does a host that never answers, by the proxy or by the routes.
    execSync("sudo iptables -I INPUT -p tcp --dport 9999 -j DROP");
    try {
      for (const how of ["", "--noproxy '*'"]) {
        const dead = `curl -s -m 20 ${how} https://allowed.test:9999/`;
        const asked = await box.commands.run(dead, { background: true });
        await other("beside a host that does not answer");
        await asked.kill();
      }
    } finally {
      execSync("sudo iptables -D INPUT -p tcp --dport 9999 -j DROP");
    }
  } finally {
    await box.files.remove(go).catch(() => {});
    for (const s of held) s.destroy();
    taker.close();
    giver.close();
  }
});
await step("an egress proxy that speaks SOCKS5", async () => {
  const went = [];
  const asked = (from) => {
    from.once("data", () => {
      from.write(Uint8Array.of(5, 0));
      from.once("data", (ask) => {
        const host = ask.subarray(4, 8).join(".");
        const port = ask.readUInt16BE(8);
        went.push(port);
        const to = net.connect(port, host, () => {
          from.write(Uint8Array.of(5, 0, 0, 1, 0, 0, 0, 0, 0, 0));
          from.pipe(to).pipe(from);
        });
        to.on("error", () => from.destroy());
      });
    });
    from.on("error", () => {});
  };
  // A small one, which notes where it was asked to go.
  const socks = net.createServer(asked);
  await new Promise((done) => socks.listen(1080, "127.0.0.1", done));
  const via = await Sandbox.create("base", {
    timeoutMs: 300_000,
    network: { egressProxy: { address: "127.0.0.1:1080" } },
  });
  try {
    assert.equal(await status(via, "https://allowed.test"), "200 200");
    assert.deepEqual(went, [443]);
    assert.equal((await via.getInfo()).network.egressProxy.address, "127.0.0.1:1080");
  } finally {
    await via.kill();
    socks.close();
  }
  // And one that is reached over TLS, with an authority of its own.
  const made = `openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=proxy.test -addext subjectAltName=DNS:proxy.test`;
  execSync(`${made} -keyout /tmp/proxy.key -out /tmp/proxy.pem 2>/dev/null`);
  const caCert = readFileSync("/tmp/proxy.pem", "utf8");
  const sealed = tls.createServer({ key: readFileSync("/tmp/proxy.key"), cert: caCert }, asked);
  await new Promise((done) => sealed.listen(1081, "127.0.0.1", done));
  const through = (serverName) =>
    Sandbox.create("base", {
      timeoutMs: 300_000,
      network: {
        egressProxy: {
          address: "127.0.0.1:1081",
          tls: { serverName, caCert },
        },
      },
    });
  const right = await through("proxy.test");
  const wrong = await through("other.test");
  try {
    went.length = 0;
    assert.equal(await status(right, "https://allowed.test"), "200 200");
    assert.deepEqual(went, [443]);
    // A proxy whose certificate has another name is told nothing.
    assert.notEqual(await status(wrong, "https://allowed.test"), "200 200");
    assert.deepEqual(went, [443]);
  } finally {
    await Promise.all([right.kill(), wrong.kill()]);
    sealed.close();
  }
});
await step("an egress proxy that wants a name and password is given them", async () => {
  // It takes one login, and notes what it was given.
  const user = "u".repeat(255);
  const password = "p".repeat(255);
  const logins = [];
  let reached = 0;
  const socks = net.createServer((from) => {
    from.on("error", () => {});
    from.once("data", (hello) => {
      if (hello[2] !== 2) return from.end(Uint8Array.of(5, 255));
      from.write(Uint8Array.of(5, 2));
      from.once("data", (login) => {
        const name = login.subarray(2, 2 + login[1]).toString();
        const rest = login.subarray(2 + login[1]);
        const given = [name, rest.subarray(1, 1 + rest[0]).toString()];
        logins.push(given);
        if (given[0] !== user || given[1] !== password) return from.end(Uint8Array.of(1, 1));
        from.write(Uint8Array.of(1, 0));
        from.once("data", (ask) => {
          reached += 1;
          const to = net.connect(ask.readUInt16BE(8), ask.subarray(4, 8).join("."), () => {
            from.write(Uint8Array.of(5, 0, 0, 1, 0, 0, 0, 0, 0, 0));
            from.pipe(to).pipe(from);
          });
          to.on("error", () => from.destroy());
        });
      });
    });
  });
  await new Promise((done) => socks.listen(1082, "127.0.0.1", done));
  const behind = (username, secret) =>
    Sandbox.create("base", {
      timeoutMs: 300_000,
      network: { egressProxy: { address: "127.0.0.1:1082", username, password: secret } },
    });
  const right = await behind(user, password);
  const wrong = await behind(user, "not-the-password");
  try {
    assert.equal(await status(right, "https://allowed.test"), "200 200");
    assert.deepEqual(logins, [[user, password]]);
    // The password is not told back.
    assert.equal((await right.getInfo()).network.egressProxy.password ?? "", "");
    assert.notEqual(await status(wrong, "https://allowed.test"), "200 200");
    assert.equal(logins.at(-1)[1], "not-the-password");
    assert.equal(reached, 1, "only the right login is let through");
    // What does not fit the protocol's length byte is refused, not cut short.
    for (const [field, name, secret] of [
      ["username", "u".repeat(256), password],
      ["password", user, "p".repeat(256)],
    ]) {
      await assert.rejects(behind(name, secret), new RegExp(`egressProxy.${field} exceeds 255`));
    }
  } finally {
    await Promise.all([right.kill(), wrong.kill()]);
    socks.close();
  }
});
await socksTarget.close();
await step("put files together, freeze and thaw, and what is gone", async () => {
  await box.files.write("/tmp/a", "one ");
  await box.files.write("/tmp/b", "two");
  const inside = {
    "X-Access-Token": box.envdAccessToken,
    "E2b-Sandbox-Id": box.sandboxId,
    "E2b-Sandbox-Port": "49983",
  };
  const post = (path, headers, body) =>
    fetch(process.env.E2B_API_URL + path, {
      method: "POST",
      headers,
      body: body && JSON.stringify(body),
    });
  const made = await post("/files/compose", inside, {
    source_paths: ["/tmp/a", "/tmp/b"],
    destination: "/tmp/whole",
  });
  assert.equal(made.status, 200);
  assert.equal(await box.files.read("/tmp/whole"), "one two");
  assert.equal(await box.files.exists("/tmp/a"), false);
  // A signed upload address does not put files together.
  const signed = new URL(await box.uploadUrl("/tmp/x", { useSignatureExpiration: 60 }));
  const refused = await post(
    `/files/compose${signed.search}`,
    { "E2b-Sandbox-Id": box.sandboxId, "E2b-Sandbox-Port": "49983" },
    {
      source_paths: ["/tmp/whole"],
      destination: "/tmp/y",
    },
  );
  assert.equal(refused.status, 401);

  const ticking = await box.commands.run("while :; do echo >>/tmp/ticks; sleep 0.1; done", {
    background: true,
  });
  const ticks = async () => Number((await box.commands.run("wc -l </tmp/ticks")).stdout);
  await new Promise((done) => setTimeout(done, 1000));
  // One freeze at a time: while another holds the lock, a second is refused.
  // The stand-in's machines each have a group of their own, named in the lock.
  const group = (await box.commands.run("cat /proc/self/cgroup")).stdout.match(
    /mv-standin\/(mv\d+)/,
  )[1];
  const lock = `/tmp/mv-frozen-${group}.lock`;
  const holder = spawn("sudo", ["flock", lock, "sh", "-c", "echo held; sleep 3"]);
  await new Promise((done) => holder.stdout.once("data", done));
  const busy = await post(...own("/freeze", inside));
  assert.deepEqual([busy.status, await busy.text()], [503, ""]);
  await new Promise((done) => holder.once("exit", done));
  // With a time to wait, the answer says how many groups stand still.
  const frozen = await post(...own("/freeze?maxWaitMs=2000", inside));
  assert.equal(frozen.status, 200);
  const report = await frozen.json();
  assert.deepEqual(Object.keys(report), [
    ..."mode visited allowlisted truncated preFrozen requested frozen notFrozen".split(" "),
    ..."failed vanished unobservable sweepMs waitMs".split(" "),
  ]);
  assert.deepEqual(
    [report.mode, report.requested, report.frozen, report.notFrozen],
    ["legacy", 2, 2, 0],
  );
  const again = await (await post(...own("/freeze?maxWaitMs=10&mode=hierarchy", inside))).json();
  assert.deepEqual([again.mode, again.visited, again.preFrozen], ["hierarchy", 2, 2]);
  // What is started now joins a frozen group, and waits for the thaw.
  let answered = false;
  const late = box.commands.run("echo late").then((r) => ((answered = true), r.stdout));
  await new Promise((done) => setTimeout(done, 800));
  assert.equal(answered, false);
  assert.equal((await post(...own("/unfreeze", inside))).status, 204);
  assert.equal(await late, "late\n");
  const before = await ticks();
  await new Promise((done) => setTimeout(done, 800));
  assert.ok((await ticks()) > before);
  await ticking.kill();
  assert.equal((await post(...own("/fsfreeze", inside))).status, 204);
  assert.equal((await post(...own("/fsthaw", inside))).status, 204);
  assert.equal(
    (await post("/access-tokens", { "X-API-KEY": process.env.E2B_API_KEY })).status,
    410,
  );
});
await step("volumes", async () => {
  const v = await Volume.create("vol1");
  await v.writeFile("/x", "vx");
  assert.equal(await v.readFile("/x"), "vx");
  await Volume.destroy(v.volumeId);
});
await step("snapshot", async () => {
  const s = await box.createSnapshot();
  assert.ok(s.snapshotId);
  const listed = async (sandboxId) =>
    (await Sandbox.listSnapshots({ sandboxId }).nextItems()).map((one) => one.snapshotId);
  assert.deepEqual(await listed(box.sandboxId), [s.snapshotId]);
  assert.deepEqual(await listed("sbx-none"), []);
});
await step("a lifetime counts from when the sandbox runs, and ends it", async () => {
  const short = await Sandbox.create("base", { timeoutMs: 2000 });
  assert.equal((await short.commands.run("echo here")).stdout, "here\n");
  await new Promise((r) => setTimeout(r, 4000));
  assert.equal(await short.isRunning(), false);
});
await step("a sandbox that lost its keeper is cleared away when its time is over", async () => {
  const there = () => spawnSync("sudo", ["test", "-e", lostDir]).status === 0;
  const until = Date.now() + 65_000;
  while (there() && Date.now() < until) await new Promise((r) => setTimeout(r, 500));
  assert.equal(there(), false);
});
await step("kill", async () => {
  assert.ok(await box.kill());
  assert.equal(await box.isRunning(), false);
});
done();
