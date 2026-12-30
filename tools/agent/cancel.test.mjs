// An answer that nobody waits for is ended at the model's server, so that no
// more is generated: through the gateway, through the delta tunnel, and when
// the chat is killed outright.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { once } from "node:events";
import { createServer } from "node:http";
import { connect } from "node:net";
import { join } from "node:path";
import { test } from "node:test";
import { createServer as createTls } from "node:tls";
import { BIN, lab } from "./chat-bench.mjs";

/** A model server that goes on writing until whoever asked closes. */
async function endless(t) {
  const seen = { asked: 0, closed: 0 };
  const server = createServer((req, res) => {
    if (req.method === "GET") return res.end('{"data":[{"id":"m"}]}');
    seen.asked++;
    res.writeHead(200, { "content-type": "text/event-stream" });
    const piece = () => res.write('data: {"choices":[{"delta":{"content":"on "}}]}\n\n');
    piece();
    const going = setInterval(piece, 100);
    res.on("close", () => {
      clearInterval(going);
      seen.closed++;
    });
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  return { seen, url: `http://127.0.0.1:${server.address().port}/v1` };
}

async function until(what, why) {
  for (let k = 0; k < 150; k++) {
    if (what()) return;
    await new Promise((r) => setTimeout(r, 100));
  }
  assert.fail(why());
}

/** TLS in front of the gateway, as a proxy would have it. */
async function secured(t, root, port) {
  const [key, cert] = [join(root, "key.pem"), join(root, "cert.pem")];
  const words = [
    ...["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2"],
    ...["-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost"],
    ...["-keyout", key, "-out", cert],
  ];
  execFileSync("openssl", words, { stdio: "ignore" });
  const server = createTls({ key: readFileSync(key), cert: readFileSync(cert) }, (s) => {
    const up = connect(port, "127.0.0.1");
    s.pipe(up).pipe(s);
    s.on("error", () => up.destroy());
    up.on("error", () => s.destroy());
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());
  return { url: `https://localhost:${server.address().port}`, cert };
}

async function bench(t, { tunnel, tls = false }) {
  const model = await endless(t);
  const l = await lab(t, []);
  const gw = {
    ...l.env,
    AGENT_CONFIG: join(l.root, "gw"),
    AGENT_STATE: join(l.root, "gw-state"),
    UPKEY: "k-up",
  };
  mkdirSync(gw.AGENT_CONFIG, { recursive: true });
  writeFileSync(
    join(gw.AGENT_CONFIG, "config.json"),
    JSON.stringify({ providers: { up: { url: model.url, key_env: "UPKEY" } } }),
  );
  l.env.FARKEY = execFileSync(BIN, ["gateway", "token"], { env: gw, encoding: "utf8" }).trim();
  const served = spawn(BIN, ["gateway", "serve", "--bind", "127.0.0.1:0"], { env: gw });
  t.after(() => served.kill());
  let log = "";
  served.stderr.on("data", (x) => (log += x));
  const [first] = await once(served.stdout, "data");
  let url = /http:\S+/u.exec(String(first))[0];
  if (tls) {
    const front = await secured(t, l.root, Number(new URL(url).port));
    url = front.url;
    Object.assign(l.env, { SSL_CERT_FILE: front.cert, CURL_CA_BUNDLE: front.cert });
  }
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  writeFileSync(
    join(l.env.AGENT_CONFIG, "config.json"),
    JSON.stringify({
      providers: {
        far: { url: `${url}/v1`, transport: "pi-native", key_env: "FARKEY" },
        delta_tunnel: tunnel,
      },
    }),
  );
  const chat = () => {
    const words = ["chat", l.src, "--fleeting", "--model", "far/up/m", "--say", "go on"];
    const child = spawn(BIN, words, { env: l.env, stdio: ["ignore", "pipe", "pipe"] });
    const got = { out: "" };
    child.stdout.on("data", (x) => (got.out += x));
    child.stderr.on("data", (x) => (got.out += x));
    t.after(() => child.kill("SIGKILL"));
    return { child, got };
  };
  return { model, chat, log: () => log };
}

for (const [name, how] of [
  ["through the tunnel", { tunnel: true }],
  ["without the tunnel", { tunnel: false }],
  ["through the tunnel over https", { tunnel: true, tls: true }],
]) {
  for (const signal of ["SIGINT", "SIGKILL"]) {
    test(`${signal} of a chat ${name} ends the request at the model's server`, async (t) => {
      const b = await bench(t, how);
      const { child, got } = b.chat();
      await until(
        () => got.out.includes("on on"),
        () => `no answer: ${got.out} ${b.log()}`,
      );
      assert.equal(b.model.seen.closed, 0);
      child.kill(signal);
      await until(
        () => b.model.seen.closed === 1,
        () => `still generating: ${b.log()}`,
      );
      assert.equal(b.model.seen.asked, 1);
      assert.equal(/tunnel \/v1\/pi\/stream/u.test(b.log()), how.tunnel);
    });
  }
}
