// OpenAI's Responses over a WebSocket, against a stand-in server.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { createServer as createSecure } from "node:https";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab } from "./chat-bench.mjs";

const frame = (text) => {
  const body = Buffer.from(text);
  const n = body.length;
  const head = n < 126 ? Buffer.from([0x81, n]) : Buffer.from([0x81, 126, n >> 8, n & 255]);
  return Buffer.concat([head, body]);
};

/** The messages of a client, one at a time. */
function hear(socket, got) {
  let have = Buffer.alloc(0);
  socket.on("data", (more) => {
    have = Buffer.concat([have, more]);
    while (have.length >= 2) {
      let n = have[1] & 127;
      let at = 2;
      if (n === 126) [n, at] = [have.readUInt16BE(2), 4];
      else if (n === 127) [n, at] = [Number(have.readBigUInt64BE(2)), 10];
      if (have.length < at + 4 + n) return;
      const mask = have.subarray(at, at + 4);
      const body = have.subarray(at + 4, at + 4 + n).map((b, i) => b ^ mask[i % 4]);
      if ((have[0] & 15) === 1) got(JSON.parse(Buffer.from(body).toString()));
      else if ((have[0] & 15) === 8) socket.end();
      have = have.subarray(at + 4 + n);
    }
  });
  socket.on("error", () => {});
}

const answer = (say, id, send) => {
  send({ type: "response.output_text.delta", delta: say });
  const content = [{ type: "output_text", text: say }];
  send({
    type: "response.output_item.done",
    item: { type: "message", role: "assistant", content },
  });
  send({
    type: "response.completed",
    response: { id, usage: { input_tokens: 9, output_tokens: 2 } },
  });
};

/** A Responses server: `socketed` answers what comes over a WebSocket. */
async function stand(t, socketed, tls) {
  const seen = { http: [], sockets: [] };
  const handle = async (req, res) => {
    seen.http.push(JSON.parse((await req.setEncoding("utf8").toArray()).join("")));
    res.writeHead(200, { "content-type": "text/event-stream" });
    answer("Over HTTP.", "r0", (e) => res.write(`data: ${JSON.stringify(e)}\n\n`));
    res.end();
  };
  const server = tls ? createSecure(tls, handle) : createServer(handle);
  server.on("upgrade", (req, socket) => {
    if (!socketed) return socket.end("HTTP/1.1 404 Not Found\r\n\r\n");
    const accept = createHash("sha1")
      .update(`${req.headers["sec-websocket-key"]}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`)
      .digest("base64");
    socket.write(
      `HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`,
    );
    const asked = [];
    seen.sockets.push({ path: req.url, auth: req.headers.authorization, asked });
    const send = (e) => socket.write(frame(JSON.stringify(e)));
    hear(socket, (message) => {
      asked.push(message);
      socketed(message, send);
    });
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  seen.url = `${tls ? "https://localhost" : "http://127.0.0.1"}:${server.address().port}/v1`;
  return seen;
}

async function chat(t, seen, providers, env = {}) {
  const l = await lab(t, []);
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  const config = { providers: { far: { url: seen.url, api: "responses" }, ...providers } };
  writeFileSync(join(l.env.AGENT_CONFIG, "config.json"), JSON.stringify(config));
  const run = () =>
    new Promise((done) => {
      const child = spawn(BIN, ["chat", l.src, "--model", "far/m"], { env: { ...l.env, ...env } });
      let out = "";
      for (const x of [child.stdout, child.stderr])
        x.setEncoding("utf8").on("data", (d) => (out += d));
      child.stdin.end("hello\n");
      child.on("close", () => done(out));
    });
  return { l, run };
}

test("openaiResponsesWebsockets asks over a socket, and only when set", async (t) => {
  for (const on of [false, true]) {
    const seen = await stand(t, (m, send) => answer("Over the socket.", "r1", send));
    const { run } = await chat(t, seen, { openaiResponsesWebsockets: on });
    const out = await run();
    assert.match(out, on ? /Over the socket\./ : /Over HTTP\./, out);
    assert.equal(seen.sockets.length, on ? 1 : 0);
    if (!on) continue;
    assert.equal(seen.http.length, 0);
    const { path, asked } = seen.sockets[0];
    assert.equal(path, "/v1/responses");
    assert.equal(asked[0].type, "response.create");
    assert.equal(asked[0].stream, undefined);
    assert.match(JSON.stringify(asked[0].input), /hello/);
  }
});

test("a server that takes no socket is asked over HTTP", async (t) => {
  const seen = await stand(t, null);
  const { run } = await chat(t, seen, { openaiResponsesWebsockets: true });
  assert.match(await run(), /Over HTTP\./);
  assert.equal(seen.http.length, 1);
});

test("an https server is reached through openssl, which checks who it is", async (t) => {
  const l = await lab(t, []);
  const [key, cert] = [join(l.root, "key.pem"), join(l.root, "cert.pem")];
  execFileSync(
    "openssl",
    [
      ...["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2"],
      ...["-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost"],
      ...["-keyout", key, "-out", cert],
    ],
    { stdio: "ignore" },
  );
  const tls = { key: readFileSync(key), cert: readFileSync(cert) };
  for (const trusted of [true, false]) {
    const seen = await stand(t, (m, send) => answer("Over a secure socket.", "r1", send), tls);
    const env = trusted ? { SSL_CERT_FILE: cert, CURL_CA_BUNDLE: cert } : {};
    const { run } = await chat(t, seen, { openaiResponsesWebsockets: true }, env);
    const out = await run();
    if (trusted) assert.match(out, /Over a secure socket\./, out);
    else assert.equal(seen.sockets.length + seen.http.length, 0, out);
  }
});

test("openaiLiveSteering puts what is typed into the answer that comes", async (t) => {
  let l;
  const seen = await stand(t, (m, send) => {
    if (m.type === "response.create") {
      send({ type: "response.created", response: { id: "r1" } });
      send({ type: "response.output_text.delta", delta: "First half. " });
      writeFileSync(join(l.state_folder(), "mail-1"), "STEER-ME");
      return;
    }
    send({ type: "response.steer.accepted" });
    const usage = { input_tokens: 9, output_tokens: 3 };
    send({
      type: "response.incomplete",
      response: { id: "r1", usage, incomplete_details: { reason: "steered" } },
    });
    send({ type: "response.created", response: { id: "r2" } });
    answer("Second half.", "r2", send);
  });
  const made = await chat(t, seen, { openaiResponsesWebsockets: true, openaiLiveSteering: true });
  l = made.l;
  l.state_folder = () => join(l.root, "state", l.state()[0]);
  const out = await made.run();
  assert.match(out, /First half\. [\s\S]*STEER-ME[\s\S]*Second half\./, out);
  const [first, steer] = seen.sockets[0].asked;
  assert.equal(first.type, "response.create");
  assert.equal(steer.type, "response.steer");
  assert.equal(steer.previous_response_id, "r1");
  assert.equal(steer.input[0].content[0].text, "STEER-ME");
  const talk = l.talk();
  assert.ok(talk.indexOf("STEER-ME") < talk.indexOf("Second half."), talk);
});
