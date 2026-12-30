// OpenAI's Responses over a WebSocket, against a stand-in server.
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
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
function hear(socket, got, stays) {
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
      else if ((have[0] & 15) === 8 && !stays) socket.end();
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

/** A certificate for `localhost` that only this test trusts. */
function certificate(root) {
  const [key, cert] = [join(root, "key.pem"), join(root, "cert.pem")];
  const words = [
    ...["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2"],
    ...["-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost"],
    ...["-keyout", key, "-out", cert],
  ];
  execFileSync("openssl", words, { stdio: "ignore" });
  return [key, cert];
}

/** A Responses server: `socketed` answers what comes over a WebSocket. */
async function stand(t, socketed, tls, stays) {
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
    hear(
      socket,
      (message) => {
        asked.push(message);
        socketed(message, send);
      },
      stays,
    );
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
  const run = (spawned) =>
    new Promise((done) => {
      const child = spawn(BIN, ["chat", l.src, "--model", "far/m"], { env: { ...l.env, ...env } });
      spawned?.(child);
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

test("usage records the first answer over a WebSocket", async (t) => {
  const seen = await stand(t, (m, send) => answer("Ready.", "r1", send));
  const { l, run } = await chat(t, seen, { openaiResponsesWebsockets: true });
  assert.match(await run(), /Ready\./);
  assert.equal(seen.http.length, 0);
  const usage = readFileSync(join(l.env.AGENT_STATE, "usage.jsonl"), "utf8");
  assert.ok(JSON.parse(usage.trim().split("\n").at(-1)).first > 0, usage);
});

test("a server that takes no socket is asked over HTTP", async (t) => {
  const seen = await stand(t, null);
  const { run } = await chat(t, seen, { openaiResponsesWebsockets: true });
  assert.match(await run(), /Over HTTP\./);
  assert.equal(seen.http.length, 1);
});

test("an https server is reached through openssl, which checks who it is", async (t) => {
  const l = await lab(t, []);
  const [key, cert] = certificate(l.root);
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
  assert.match(out, /First half\.[\s\S]*STEER-ME[\s\S]*Second half\./, out);
  const [first, steer] = seen.sockets[0].asked;
  assert.equal(first.type, "response.create");
  assert.equal(steer.type, "response.steer");
  assert.equal(steer.previous_response_id, "r1");
  assert.equal(steer.input[0].content[0].text, "STEER-ME");
  const talk = JSON.stringify(l.talk());
  assert.ok(talk.indexOf("STEER-ME") < talk.indexOf("Second half."), talk);
});

test("openssl ends with our program, though the server never closes", async (t) => {
  const l = await lab(t, []);
  const [key, cert] = certificate(l.root);
  const running = (seen) => {
    const port = new URL(seen.url).port;
    return spawnSync("pgrep", ["-f", `s_client .*-connect localhost:${port}`]).status === 0;
  };
  for (const killed of [false, true]) {
    let ran = false;
    let child;
    const socketed = (m, send) => {
      ran = running(seen);
      if (killed) child.kill("SIGKILL");
      else answer("Done.", "r1", send);
    };
    const tls = { key: readFileSync(key), cert: readFileSync(cert) };
    const seen = await stand(t, socketed, tls, true);
    const env = { SSL_CERT_FILE: cert, CURL_CA_BUNDLE: cert };
    const made = await chat(t, seen, { openaiResponsesWebsockets: true }, env);
    const done = made.run((c) => (child = c));
    await done;
    assert.ok(ran, "openssl was not seen while it asked");
    for (let k = 0; k < 100 && running(seen); k++) await new Promise((r) => setTimeout(r, 50));
    assert.ok(!running(seen), killed ? "left after a kill" : "left after the end");
  }
});

test("on the same socket only what is new is sent, after the last answer's id", async (t) => {
  let lost = false;
  const seen = await stand(t, (m, send) => {
    const n = seen.sockets[0].asked.length;
    if (lost && m.previous_response_id)
      return send({ type: "error", error: { code: "previous_response_not_found" } });
    if (n === 1) {
      send({
        type: "response.output_item.done",
        item: {
          type: "function_call",
          call_id: "c1",
          name: "bash",
          arguments: '{"command":"echo hi"}',
        },
      });
      return send({ type: "response.completed", response: { id: "r1", usage: {} } });
    }
    answer("Done.", `r${n}`, send);
  });
  for (const gone of [false, true]) {
    lost = gone;
    seen.sockets.length = 0;
    const { run } = await chat(t, seen, { openaiResponsesWebsockets: true });
    const out = await run();
    assert.match(out, /Done\./, out);
    assert.equal(seen.sockets.length, 1);
    const [first, next, again] = seen.sockets[0].asked;
    assert.equal(first.previous_response_id, undefined);
    assert.equal(next.previous_response_id, "r1");
    assert.deepEqual(
      next.input.map((x) => x.type),
      ["function_call_output"],
    );
    assert.equal(next.instructions, first.instructions);
    if (!gone) assert.equal(again, undefined);
    else {
      assert.equal(again.previous_response_id, undefined);
      assert.ok(again.input.length > 2, JSON.stringify(again.input));
    }
  }
});
