// What envd does inside a sandbox: files, processes, watching and ports, asked
// as E2B's own programs ask. Plain requests in the documented shapes, as the
// official SDK is not on this computer.
import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { request } from "node:http";
import { test } from "node:test";
import { box, image, server, until } from "./box.mjs";

const skip = !existsSync("/opt/homebrew/opt/e2fsprogs/sbin/mke2fs") && "needs mke2fs";

const envelope = (message, flag = 0) => {
  const body = Buffer.from(JSON.stringify(message));
  const head = Buffer.alloc(5);
  head[0] = flag;
  head.writeUInt32BE(body.length, 1);
  return Buffer.concat([head, body]);
};
const plain = (b64) => Buffer.from(b64, "base64").toString();
const b64 = (text) => Buffer.from(text).toString("base64");

/** A sandbox to talk to, with the headers the SDK sends to envd. */
async function sandbox(t) {
  const b = box(t);
  image(b, "tiny");
  const s = await server(b);
  await s.want(202, "POST", "/v3/templates", { name: "tiny", cpuCount: 1, memoryMB: 192 });
  const made = await s.want(201, "POST", "/sandboxes", { templateID: "tiny", timeout: 600 });
  const id = made.sandboxID;
  const token = made.envdAccessToken;
  const to = {
    "X-API-KEY": "",
    "X-Access-Token": token,
    "E2b-Sandbox-Id": id,
    "E2b-Sandbox-Port": "49983",
  };
  const rpc = (status, method, body) =>
    s.want(status, "POST", `/${method}`, body, { ...to, "Content-Type": "application/json" });
  /** Opens a stream and gives its messages one by one. */
  const stream = async (method, message, headers = {}) => {
    const stop = new AbortController();
    const r = await fetch(`${s.base}/${method}`, {
      method: "POST",
      headers: { ...to, "Content-Type": "application/connect+json", ...headers },
      body: envelope(message),
      signal: stop.signal,
    });
    assert.equal(r.status, 200, `${method}: ${r.status}`);
    const reader = r.body.getReader();
    let held = Buffer.alloc(0);
    const next = async () => {
      for (;;) {
        if (held.length >= 5 && held.length >= 5 + held.readUInt32BE(1)) {
          const size = held.readUInt32BE(1);
          const got = { flag: held[0], ...JSON.parse(held.subarray(5, 5 + size)) };
          held = held.subarray(5 + size);
          return got;
        }
        const { value, done } = await reader.read();
        assert.ok(!done, `${method} ended early`);
        held = Buffer.concat([held, value]);
      }
    };
    const all = async () => {
      const got = [];
      for (;;) {
        const m = await next();
        got.push(m);
        if (m.flag === 2) return got;
      }
    };
    return { next, all, stop: () => stop.abort() };
  };
  const run = async (words, more = {}) => {
    const run = await stream("process.Process/Start", {
      process: { cmd: "/probe", args: words },
      ...more,
    });
    const got = await run.all();
    const data = (kind) =>
      got.map((m) => (m.event?.data?.[kind] ? plain(m.event.data[kind]) : "")).join("");
    return {
      out: data("stdout"),
      err: data("stderr"),
      pty: data("pty"),
      pid: got[0].event.start.pid,
      end: got.find((m) => m.event?.end)?.event.end,
      last: got.at(-1),
    };
  };
  return { b, s, id, made, token, to, rpc, stream, run };
}

test("processes are started, followed, fed, resized and killed", { skip }, async (t) => {
  const { b, s, id, to, rpc, stream, run } = await sandbox(t);
  await s.want(401, "POST", "/process.Process/List", {}, { ...to, "X-Access-Token": "no" });

  const both = await run(["both"]);
  assert.deepEqual(
    [both.out, both.err, both.end.exitCode, both.end.exited],
    ["out\n", "err\n", 3, true],
  );
  assert.deepEqual(both.last, { flag: 2 });
  const env = await run(["env", "GREETING"]);
  assert.equal(env.out, "none\n/\n");
  const given = await stream("process.Process/Start", {
    process: { cmd: "/probe", args: ["env", "GREETING"], envs: { GREETING: "hi" }, cwd: "/tmp" },
  });
  const said = (await given.all())
    .map((m) => (m.event?.data ? plain(m.event.data.stdout) : ""))
    .join("");
  assert.equal(said, "hi\n/tmp\n");

  // Input, from a start that keeps it open.
  const cat = await stream("process.Process/Start", {
    process: { cmd: "/probe", args: ["cat"] },
    tag: "cat",
    stdin: true,
  });
  const { pid } = (await cat.next()).event.start;
  const { processes } = await rpc(200, "process.Process/List", {});
  assert.deepEqual(
    processes.map((p) => [p.pid, p.tag, p.config.args]),
    [[pid, "cat", ["cat"]]],
  );
  await rpc(200, "process.Process/SendInput", { process: { pid }, input: { stdin: b64("one\n") } });
  assert.equal(plain((await cat.next()).event.data.stdout), "one\n");
  // Leaving the stream leaves the process running; it can be joined again.
  cat.stop();
  const again = await stream("process.Process/Connect", { process: { tag: "cat" } });
  assert.equal((await again.next()).event.start.pid, pid);
  await fetch(`${s.base}/process.Process/StreamInput`, {
    method: "POST",
    headers: { ...to, "Content-Type": "application/connect+json" },
    body: Buffer.concat([
      envelope({ start: { process: { pid } } }),
      envelope({ data: { input: { stdin: b64("two\n") } } }),
    ]),
  });
  assert.equal(plain((await again.next()).event.data.stdout), "two\n");
  await rpc(200, "process.Process/CloseStdin", { process: { pid } });
  assert.equal((await again.next()).event.end.exitCode, 0);
  await rpc(404, "process.Process/SendSignal", { process: { pid }, signal: "SIGNAL_SIGKILL" });

  // A terminal: its size, and a change of it.
  const tty = await stream("process.Process/Start", {
    process: { cmd: "/probe", args: ["size-later"] },
    pty: { size: { cols: 70, rows: 20 } },
  });
  const terminal = (await tty.next()).event.start.pid;
  await rpc(200, "process.Process/Update", {
    process: { pid: terminal },
    pty: { size: { cols: 66, rows: 33 } },
  });
  await rpc(200, "process.Process/SendInput", {
    process: { pid: terminal },
    input: { pty: b64("x\n") },
  });
  const shown = (await tty.all())
    .map((m) => (m.event?.data?.pty ? plain(m.event.data.pty) : ""))
    .join("");
  assert.match(shown, /size 33x66/);

  const sleeper = await stream("process.Process/Start", {
    process: { cmd: "/probe", args: ["sleep"] },
  });
  const asleep = (await sleeper.next()).event.start.pid;
  await rpc(200, "process.Process/SendSignal", {
    process: { pid: asleep },
    signal: "SIGNAL_SIGKILL",
  });
  const killed = (await sleeper.all()).find((m) => m.event?.end).event.end;
  // As envd of E2B says an end by a signal.
  assert.deepEqual([killed.exitCode, killed.exited], [-1, false]);

  const late = await stream(
    "process.Process/Start",
    { process: { cmd: "/probe", args: ["sleep"] } },
    { "Connect-Timeout-Ms": "1500" },
  );
  assert.equal((await late.all()).at(-1).error.code, "deadline_exceeded");
  // The command line reads the same log, without its frames.
  const same = await run(["words", "kept"], { tag: "w" });
  assert.ok(same.pid > 0);
  // It counts its commands itself, from 1, and does not go by their process.
  const last = JSON.parse(b.ok("ps", id, "--json")).at(-1);
  assert.equal(b.ok("logs", id, String(last.id)), "kept\n");
});

test("files are written, read, listed, moved, removed and watched", { skip }, async (t) => {
  const { s, to, rpc, stream } = await sandbox(t);
  const file = (path, more = "") => `/files?path=${encodeURIComponent(path)}${more}`;

  await rpc(200, "filesystem.Filesystem/MakeDir", { path: "/tmp/w" });
  await rpc(409, "filesystem.Filesystem/MakeDir", { path: "/tmp/w" });
  const watch = await stream("filesystem.Filesystem/WatchDir", { path: "/tmp/w" });
  assert.deepEqual(await watch.next(), { flag: 0, start: {} });
  const { watcherId } = await rpc(200, "filesystem.Filesystem/CreateWatcher", { path: "/tmp/w" });

  const put = await s.want(200, "POST", file("/tmp/w/one"), "first\n", {
    ...to,
    "Content-Type": "application/octet-stream",
  });
  assert.deepEqual(put, [{ name: "one", type: "file", path: "/tmp/w/one" }]);
  const seen = (await watch.next()).filesystem;
  assert.deepEqual([seen.name, seen.type], ["one", "EVENT_TYPE_CREATE"]);
  watch.stop();

  const form = new FormData();
  form.append("file", new Blob(["2".repeat(3_000_000)]), "/tmp/w/big");
  form.append("file", new Blob(["\r\n--x\r\n"]), "/tmp/w/marks");
  const sent = await fetch(`${s.base}/files`, { method: "POST", headers: to, body: form });
  assert.deepEqual(
    (await sent.json()).map((f) => f.name),
    ["big", "marks"],
  );
  const big = await s.ask("GET", file("/tmp/w/big"), undefined, to);
  assert.equal(big.text, "2".repeat(3_000_000));
  assert.equal((await s.ask("GET", file("/tmp/w/marks"), undefined, to)).text, "\r\n--x\r\n");
  await s.want(404, "GET", file("/tmp/w/none"), undefined, to);

  const events = await until(async () => {
    const got = await rpc(200, "filesystem.Filesystem/GetWatcherEvents", { watcherId });
    return got.events.length > 0 && got.events;
  });
  assert.ok(events.some((e) => e.name === "one" && e.type === "EVENT_TYPE_CREATE"));
  await rpc(200, "filesystem.Filesystem/RemoveWatcher", { watcherId });
  await rpc(404, "filesystem.Filesystem/GetWatcherEvents", { watcherId });

  const { entry } = await rpc(200, "filesystem.Filesystem/Stat", { path: "/tmp/w/one" });
  assert.deepEqual([entry.name, entry.type, entry.size], ["one", "FILE_TYPE_FILE", "6"]);
  assert.ok(Date.parse(entry.modifiedTime) > Date.now() - 600_000);
  await rpc(200, "filesystem.Filesystem/Move", {
    source: "/tmp/w/one",
    destination: "/tmp/w/sub/two",
  });
  const listed = await rpc(200, "filesystem.Filesystem/ListDir", { path: "/tmp/w", depth: 2 });
  assert.deepEqual(listed.entries.map((e) => e.path).sort(), [
    "/tmp/w/big",
    "/tmp/w/marks",
    "/tmp/w/sub",
    "/tmp/w/sub/two",
  ]);
  await s.want(
    200,
    "POST",
    "/files/compose",
    { source_paths: ["/tmp/w/sub/two", "/tmp/w/marks"], destination: "/tmp/w/joined" },
    to,
  );
  assert.equal(
    (await s.ask("GET", file("/tmp/w/joined"), undefined, to)).text,
    "first\n\r\n--x\r\n",
  );
  await rpc(200, "filesystem.Filesystem/Remove", { path: "/tmp/w" });
  await rpc(404, "filesystem.Filesystem/Stat", { path: "/tmp/w" });
  assert.equal((await s.ask("GET", "/health", undefined, to)).status, 204);
  assert.ok((await s.want(200, "GET", "/metrics", undefined, to)).mem_total > 0);
});

test("a port of a sandbox is reached by path, by headers and by name", { skip }, async (t) => {
  const { b, s, id, made } = await sandbox(t);
  b.ok("exec", id, "--detach", "--", "/probe", "page");
  const traffic = { "X-API-KEY": "", "e2b-traffic-access-token": made.trafficAccessToken };
  await s.want(403, "GET", `/sandboxes/${id}/ports/3000/`, undefined, { "X-API-KEY": "" });
  const byPath = await until(async () => {
    const r = await s.ask("GET", `/sandboxes/${id}/ports/3000/a/b?x=1`, undefined, traffic);
    return r.status === 200 && r;
  });
  assert.match(byPath.text, /^GET \/a\/b\?x=1 HTTP\/1\.1\r\n/);
  assert.match(byPath.headers.get("content-security-policy"), /^sandbox/);
  assert.doesNotMatch(byPath.text, /traffic-access-token|x-api-key/i);

  const byHeader = await s.ask("GET", "/seen", undefined, {
    ...traffic,
    "E2b-Sandbox-Id": id,
    "E2b-Sandbox-Port": "3000",
  });
  assert.match(byHeader.text, /^GET \/seen HTTP/);
  const byName = await new Promise((done, fail) => {
    const r = request(
      {
        host: "127.0.0.1",
        port: s.port,
        path: "/named",
        headers: { host: `3000-${id}.localhost:${s.port}`, ...traffic },
      },
      (a) => {
        let text = "";
        a.on("data", (d) => (text += d));
        a.on("end", () => done({ text, policy: a.headers["content-security-policy"] }));
      },
    );
    r.on("error", fail);
    r.end();
  });
  assert.match(byName.text, /^GET \/named HTTP/);
  assert.equal(byName.policy, undefined);
  await s.want(502, "GET", `/sandboxes/${id}/ports/4000/`, undefined, traffic);
});
