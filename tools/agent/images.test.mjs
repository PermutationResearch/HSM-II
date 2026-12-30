// Pictures on their way to a model: images.* settings and `agent images`.
import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { execFile, execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import {
  appendFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { homedir, networkInterfaces, userInfo } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";
import { crc32, deflateSync } from "node:zlib";

const BIN = process.env.AGENT_BIN ?? resolve(import.meta.dirname, "agent");
const DOT =
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

/** A stand-in model: `script` holds the answers in turn, then it says `done`. */
async function lab(t) {
  const got = [];
  const script = [];
  const server = createServer(async (req, res) => {
    const body = JSON.parse((await req.setEncoding("utf8").toArray()).join(""));
    got.push(body);
    const next = script.shift() ?? { content: "done" };
    if (next.status) {
      res.statusCode = next.status;
      return res.end(JSON.stringify({ error: { message: next.error } }));
    }
    const choice = { finish_reason: next.tool_calls ? "tool_calls" : "stop" };
    if (!body.stream) {
      res.setHeader("content-type", "application/json");
      return res.end(JSON.stringify({ choices: [{ ...choice, message: next }] }));
    }
    res.setHeader("content-type", "text/event-stream");
    res.end(
      `data: ${JSON.stringify({ choices: [{ ...choice, delta: next }] })}\n\ndata: [DONE]\n\n`,
    );
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  const root = realpathSync(mkdtempSync(join(homedir(), ".agent-images-")));
  t.after(() => {
    // The server of pictures and its tunnel, where a test started them.
    for (const name of ["server", "tunnel"]) {
      const mark = join(root, "state/blobs", name);
      if (!existsSync(mark)) continue;
      try {
        process.kill(Number(readFileSync(mark, "utf8")));
      } catch {}
    }
    rmSync(root, { recursive: true, force: true });
  });
  const work = join(root, "work");
  mkdirSync(work);
  mkdirSync(join(root, "config"));
  writeFileSync(join(work, "dot.png"), Buffer.from(DOT, "base64"));
  const url = `http://127.0.0.1:${server.address().port}/v1`;
  const set = (images = {}, more = {}) =>
    writeFileSync(
      join(root, "config/config.json"),
      JSON.stringify({ providers: { stand: { url } }, chat: { pictures: true }, images, ...more }),
    );
  set();
  const env = {
    PATH: process.env.PATH,
    HOME: homedir(),
    AGENT_CONFIG: join(root, "config"),
    AGENT_STATE: join(root, "state"),
  };
  const run = (args) =>
    new Promise((done) => {
      const child = execFile(BIN, args, { env, cwd: work, timeout: 600_000 }, (e, out, err) =>
        done({ code: e?.code ?? 0, out, err }),
      );
      child.stdin.end();
    });
  /** One question, during which the model reads these paths. */
  const read = async (...paths) => {
    got.length = 0;
    script.push({
      tool_calls: paths.map((path, index) => ({
        index,
        id: `r${index}`,
        type: "function",
        function: { name: "read", arguments: JSON.stringify({ path }) },
      })),
    });
    const r = await run(["chat", "--model", "stand/m", "--say", "look"]);
    assert.equal(r.code, 0, r.err + r.out);
    return r;
  };
  const last = () => JSON.stringify(got.at(-1));
  return { got, script, root, work, set, run, read, last, env };
}

const pictures = (body) => body.match(/"type":"image_url"/g)?.length ?? 0;

test("read ?q= asks a model about the picture, by the routing and time set", async (t) => {
  const l = await lab(t);
  l.set({}, { modelRoles: { vision: "stand/eyes" } });
  l.script.push();
  const ask = async () => {
    l.got.length = 0;
    l.script.length = 0;
    const call = { name: "read", arguments: JSON.stringify({ path: "dot.png?q=what colour" }) };
    l.script.push(
      { tool_calls: [{ index: 0, id: "r", type: "function", function: call }] },
      { content: "RED" },
    );
    const r = await l.run(["chat", "--model", "stand/m", "--say", "look"]);
    assert.equal(r.code, 0, r.err + r.out);
    return l.got[1];
  };
  let asked = await ask();
  assert.equal(asked.model, "eyes");
  assert.match(JSON.stringify(asked), /data:image[^]*what colour/);
  assert.match(l.last(), /RED/);
  l.set({ questionRouting: "active" }, { modelRoles: { vision: "stand/eyes" } });
  asked = await ask();
  assert.equal(asked.model, "m");
});

test("noAutoResize sends the file as it is", async (t) => {
  const l = await lab(t);
  await l.read("dot.png");
  assert.match(l.last(), /data:image\/jpeg/);
  l.set({ noAutoResize: true });
  await l.read("dot.png");
  assert.ok(l.last().includes(`data:image/png;base64,${DOT}`), l.last().slice(0, 2000));
});

test("a model that cannot see is given a description where asked for", async (t) => {
  const l = await lab(t);
  const at = join(l.root, "config/config.json");
  const blind = (images) => {
    l.set(images, { modelRoles: { vision: "stand/eyes" } });
    const conf = JSON.parse(readFileSync(at, "utf8"));
    conf.chat.pictures = false;
    writeFileSync(at, JSON.stringify(conf));
  };
  blind({});
  await l.read("dot.png");
  assert.match(l.last(), /which this model cannot see/);
  blind({ describeForTextModels: true });
  const call = { name: "read", arguments: '{"path":"dot.png"}' };
  l.got.length = 0;
  l.script.push(
    { tool_calls: [{ index: 0, id: "r", type: "function", function: call }] },
    { content: "A-RED-DOT" },
  );
  await l.run(["chat", "--model", "stand/m", "--say", "look"]);
  assert.equal(l.got[1].model, "eyes");
  assert.match(l.last(), /what the picture shows\]\\nA-RED-DOT/);
});

test("the oldest pictures are left out beyond what a provider takes, in steps", async (t) => {
  const l = await lab(t);
  // A model asks for at most 64 things at once, so in rounds.
  const many = async () => {
    l.got.length = 0;
    for (let round = 0; round < 9; round++) {
      l.script.push({
        tool_calls: Array.from({ length: 56 }, (_, index) => ({
          index,
          id: `r${round}-${index}`,
          type: "function",
          function: { name: "read", arguments: '{"path":"dot.png"}' },
        })),
      });
    }
    const r = await l.run(["chat", "--model", "stand/m", "--say", "look"]);
    assert.equal(r.code, 0, r.err + r.out);
    return pictures(l.last());
  };
  // At their own few bytes, so that the talk has room for all of them.
  l.set({ evictionStep: 0, noAutoResize: true });
  assert.equal(await many(), 500);
  l.set({ evictionStep: 10, noAutoResize: true });
  assert.equal(await many(), 454);
});

test("images.urls: a command gives the address, and a failed fetch falls back", async (t) => {
  const l = await lab(t);
  const urls = { enabled: true, command: "/bin/echo up https://pics.example/{ext}" };
  l.set({ urls });
  await l.read("dot.png");
  assert.match(l.last(), /"url":"https:\/\/pics\.example\/jpg"/);
  l.got.length = 0;
  const call = { name: "read", arguments: '{"path":"dot.png"}' };
  l.script.push(
    { tool_calls: [{ index: 0, id: "r", type: "function", function: call }] },
    { status: 400, error: "could not fetch image url" },
  );
  const r = await l.run(["chat", "--model", "stand/m", "--say", "look"]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(l.last(), /data:image\/jpeg;base64/);
});

test("images.urls: our own server serves what was sent, for its hours", async (t) => {
  const l = await lab(t);
  l.set({ urls: { enabled: true, backends: ["direct"] } });
  await l.read("dot.png");
  const url = l.last().match(/http:\/\/127\.0\.0\.1:7467\/[0-9a-f]+\.jpg/)[0];
  const got = await fetch(url);
  assert.equal(got.status, 200);
  assert.equal(got.headers.get("content-type"), "image/jpeg");
  assert.equal((await fetch(url.replace(/[0-9a-f]+\.jpg$/, "server"))).status, 404);
  const status = JSON.parse((await l.run(["images", "status", "--json"])).out);
  assert.equal(status.kept, 1);
  l.set({ urls: { enabled: true, ttlHours: 0.0000001 } });
  assert.match((await l.run(["images", "purge"])).out, /1 pictures would be removed/);
  assert.match((await l.run(["images", "purge", "--apply"])).out, /1 pictures removed/);
  assert.equal((await fetch(url)).status, 404);
  assert.match((await l.run(["images", "doctor"])).out, /cannot reach 127\.0\.0\.1/);
});

/** A PNG of random dots, which no program can make much smaller. */
function noise(side) {
  const chunk = (kind, data) => {
    const body = Buffer.concat([Buffer.from(kind), data]);
    const out = Buffer.alloc(body.length + 8);
    out.writeUInt32BE(data.length);
    body.copy(out, 4);
    out.writeUInt32BE(crc32(body), body.length + 4);
    return out;
  };
  const head = Buffer.alloc(13);
  head.writeUInt32BE(side, 0);
  head.writeUInt32BE(side, 4);
  head.set([8, 2], 8);
  const rows = Buffer.concat(
    Array.from({ length: side }, () => Buffer.concat([Buffer.alloc(1), randomBytes(side * 3)])),
  );
  return Buffer.concat([
    Buffer.from("89504e470d0a1a0a", "hex"),
    chunk("IHDR", head),
    chunk("IDAT", deflateSync(rows)),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

test("a picture counts for what a model takes it for, not for the length of its file", async (t) => {
  const l = await lab(t);
  writeFileSync(join(l.work, "note.txt"), "a note to keep\n");
  writeFileSync(join(l.work, "noise.png"), noise(700));
  await l.read("note.txt", ...Array(12).fill("noise.png"));
  const sent = l.last();
  assert.ok(sent.length > 1_000_000, String(sent.length));
  assert.equal(pictures(sent), 12);
  assert.ok(sent.includes("a note to keep"));
});

test("a small picture stays small", async (t) => {
  const l = await lab(t);
  await l.read("dot.png");
  assert.ok(l.last().match(/base64,([^"]+)/)[1].length < 4000);
});

const elsewhere = Object.values(networkInterfaces())
  .flat()
  .find((x) => x.family === "IPv4" && !x.internal)?.address;

test("images.urls.bindHost: the pictures are served to another address", async (t) => {
  // It opens a port to the network, which is for a throwaway machine and not a person's own.
  if (process.platform !== "linux") return t.skip("opens a port to the network");
  if (!elsewhere) return t.skip("this machine has only the loopback address");
  const l = await lab(t);
  l.set({ urls: { enabled: true, backends: ["direct"], bindHost: elsewhere } });
  await l.read("dot.png");
  const url = l.last().match(new RegExp(`http://${elsewhere}:7467/[0-9a-f]+\\.jpg`))[0];
  assert.equal((await fetch(url)).status, 200);
});

test("images.urls.ssh*: the pictures are reached through a tunnel to an sshd", async (t) => {
  // It writes to the known_hosts of whoever runs it, so only a throwaway test machine asks for it.
  if (!process.env.AGENT_TEST_SSHD) return t.skip("AGENT_TEST_SSHD is not set");
  const l = await lab(t);
  const at = (name) => join(l.root, name);
  const keygen = (name) =>
    execFileSync("ssh-keygen", ["-q", "-t", "ed25519", "-N", "", "-f", at(name)]);
  keygen("host_key");
  keygen("user_key");
  const agent = execFileSync("ssh-agent", ["-a", at("agent.sock")], { encoding: "utf8" });
  t.after(() => process.kill(Number(agent.match(/SSH_AGENT_PID=(\d+)/)[1])));
  l.env.SSH_AUTH_SOCK = at("agent.sock");
  execFileSync("ssh-add", ["-q", at("user_key")], { env: l.env });
  const sshd = spawn("/usr/sbin/sshd", [
    ...["-D", "-f", "/dev/null", "-h", at("host_key"), "-p", "2222"],
    ...["-o", "ListenAddress=127.0.0.1", "-o", "StrictModes=no", "-o", "PidFile=none"],
    ...["-o", `AuthorizedKeysFile=${at("user_key.pub")}`],
  ]);
  t.after(() => sshd.kill());
  // ssh takes the hosts it knows from the user's own folder, whatever HOME says.
  const folder = join(userInfo().homedir, ".ssh");
  mkdirSync(folder, { recursive: true, mode: 0o700 });
  const known = join(folder, "known_hosts");
  const before = existsSync(known) ? readFileSync(known) : null;
  t.after(() => (before ? writeFileSync(known, before) : rmSync(known, { force: true })));
  appendFileSync(known, `[127.0.0.1]:2222 ${readFileSync(at("host_key.pub"), "utf8")}`);
  await new Promise((r) => setTimeout(r, 500));
  const urls = {
    enabled: true,
    backends: ["ssh"],
    sshTarget: `ssh://${userInfo().username}@127.0.0.1:2222`,
    sshRemotePort: 7468,
    publicBaseUrl: "http://127.0.0.1:7468",
  };
  l.set({ urls });
  await l.read("dot.png");
  const url = l.last().match(/http:\/\/127\.0\.0\.1:7468\/[0-9a-f]+\.jpg/)[0];
  let got;
  for (let k = 0; k < 40 && got?.status !== 200; k++) {
    await new Promise((r) => setTimeout(r, 250));
    got = await fetch(url).catch(() => undefined);
  }
  assert.equal(got?.status, 200);
});
