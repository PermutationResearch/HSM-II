// Speech: dictation, reading aloud and talking by voice, with programs and a
// server that stand in for a microphone, a loudspeaker and a model.
import assert from "node:assert/strict";
import { rpc } from "./rpc-client.mjs";
import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { once } from "node:events";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab, typing } from "./chat-bench.mjs";

/** Says `parts` seconds of silence (s) and speech (v), then stays silent. */
const MIC = `#!/usr/bin/env python3
import math,os,struct,sys,time
rate=int(os.environ["RATE"])
def out(kind,s):
    n=int(rate*float(s));a=6000 if kind=="v" else 12
    for k in range(0,n,rate//50):
        sys.stdout.buffer.write(b"".join(struct.pack("<h",int(a*math.sin((k+j)*0.2))) for j in range(min(rate//50,n-k))))
        sys.stdout.buffer.flush();time.sleep(0.004)
for p in os.environ.get("PARTS","s0.5 v1 s0.8 v1").split(): out(p[0],p[1:])
while True: out("s",0.02);time.sleep(0.016)
`;
/** Writes down whatever it gets as the next of these. */
const EAR = `#!/usr/bin/env python3
import os,wave
w=wave.open(os.environ["FILE"]);assert (w.getframerate(),w.getnchannels(),w.getsampwidth())==(16000,1,2)
f=os.environ["COUNT"];n=len(open(f).read()) if os.path.exists(f) else 0
open(f,"a").write("x")
print([" Hello there,"," general Kenobi."," (music)"][min(n,2)]);open(f+".len","a").write("%.1f "%(w.getnframes()/16000))
`;

async function sound(t, voice = {}, replies = []) {
  const l = await lab(t, replies);
  const bin = join(l.root, "bin");
  mkdirSync(bin);
  for (const [name, text] of [
    ["mic", MIC],
    ["ear", EAR],
  ]) {
    writeFileSync(join(bin, name), text);
    chmodSync(join(bin, name), 0o755);
  }
  l.env.COUNT = join(l.root, "count");
  l.played = join(l.root, "played");
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(
    join(l.root, "config", "config.json"),
    JSON.stringify({
      chat: { words: "off", spelling: false },
      voice: {
        record: join(bin, "mic"),
        transcribe: join(bin, "ear"),
        play: `exec cat >> ${l.played}`,
        play_file: `cat "$FILE" >> ${l.played}`,
        ...voice,
      },
    }),
  );
  return l;
}
const chat = (l) => ["chat", l.src, "--url", l.url, "--model", "m"];
const wait = (ms) =>
  new Promise((r) => {
    setTimeout(r, ms);
  });
async function until(what, why) {
  for (let k = 0; k < 400; k += 1) {
    const x = what();
    if (x) return x;
    await wait(25);
  }
  return assert.fail(`never: ${why}`);
}
const run = async (l, args, env = {}) => {
  const child = spawn(BIN, args, {
    cwd: l.src,
    env: { ...l.env, ...env },
    stdio: ["ignore", "pipe", "pipe"],
  });
  const r = { out: "", err: "" };
  child.stdout.on("data", (d) => (r.out += d));
  child.stderr.on("data", (d) => (r.err += d));
  [r.code] = await once(child, "close");
  return r;
};

test("/dictate writes at each pause what was said, and stops at Enter", async (t) => {
  const l = await sound(t);
  const s = await typing(t, l, ...chat(l));
  await s.see(/›/);
  s.type("/dictate\r");
  await s.see(/● recording/);
  await s.see(/› Hello there,/, "the first part while the second is spoken");
  await s.see(/› Hello there, general Kenobi\./);
  s.type("\r");
  await wait(600);
  assert.equal(l.asked.length, 0, "it is not sent by itself");
  s.type(" And more\r");
  await until(() => l.asked.length > 0, "a question");
  assert.match(l.asked[0].body.messages.at(-1).content, /Hello there, general Kenobi\. And more/);
  const long = readFileSync(`${l.env.COUNT}.len`, "utf8").trim().split(" ").map(Number);
  assert.ok(
    long.length === 2 && long.every((x) => x > 0.9 && x < 1.7),
    `cut around the words: ${long}`,
  );
});

test("holding space records and letting go sends, if so set; a tap is a space", async (t) => {
  const l = await sound(t, { hold: true, submit: "release-complete" });
  const s = await typing(t, l, ...chat(l));
  await s.see(/›/);
  s.type("a b");
  await wait(300);
  s.type(" ");
  await wait(300);
  for (let k = 0; k < 90; k += 1) {
    s.type(" ");
    await wait(35);
  }
  await until(() => l.asked.length > 0, "a question at release");
  assert.match(l.asked[0].body.messages.at(-1).content, /a b +Hello there, general Kenobi\./);
  assert.doesNotMatch(l.asked[0].body.messages.at(-1).content, / {4}/);
});

test("Ctrl-C drops a dictation, and trouble with the microphone is told", async (t) => {
  const l = await sound(t);
  const s = await typing(t, l, ...chat(l));
  await s.see(/›/);
  s.type("/dictate\r");
  await s.see(/Hello there/);
  s.type("\u0003");
  await wait(400);
  s.type("typed\r");
  await until(() => l.asked.length > 0, "a question");
  assert.doesNotMatch(l.asked[0].body.messages.at(-1).content, /Hello/);
  const b = await sound(t, { record: "echo no microphone >&2; exit 1" });
  const x = await typing(t, b, ...chat(b));
  await x.see(/›/);
  x.type("/dictate\r");
  await x.see(/cannot record: no microphone/);
});

test("agent say and /say read text aloud, without code and marks", async (t) => {
  const said = "Done, see **the file**.\n\n```\nsecret code\n```\nAll [is well](http://x.y).";
  const l = await sound(
    t,
    { say: 'cat "$TEXT_FILE" > "$OUT"; echo " $VOICE $SPEED" >> "$OUT"', aloud: true },
    [{ say: said }],
  );
  const r = await run(l, ["say", "good morning", "--voice", "edwin", "--speed", "1.2"]);
  assert.equal(r.code, 0, r.err);
  assert.equal(readFileSync(l.played, "utf8"), "good morning edwin 1.20\n");
  const out = join(l.root, "x.wav");
  writeFileSync(join(l.src, "notes.md"), "from a file");
  assert.equal((await run(l, ["say", "-f", "notes.md", "-o", out])).code, 0);
  assert.match(readFileSync(out, "utf8"), /^from a file/);
  assert.notEqual((await run(l, ["say"])).code, 0);
  const s = await typing(t, l, ...chat(l));
  await s.see(/›/);
  s.type("go\r");
  const heard = () => readFileSync(l.played, "utf8");
  await until(() => heard().includes("All is well."), "the answer aloud");
  assert.match(heard(), /Done, see the file\./);
  assert.doesNotMatch(heard(), /secret|http/);
});

/** Speaks and listens as OpenAI's servers do. */
async function server(t, on) {
  const s = { got: [], heads: [], forms: [] };
  const http = createServer(async (req, res) => {
    const body = [];
    for await (const c of req) body.push(c);
    s.forms.push([req.url, req.headers, Buffer.concat(body).toString("latin1")]);
    if (req.url.includes("/realtime/calls")) {
      res.writeHead(201, { Location: "/v1/realtime/calls/rtc_1" });
      res.end(s.answer ? await s.answer(Buffer.concat(body).toString()) : "v=0 answer\r\n");
    } else if (req.url.endsWith("/transcriptions"))
      res.end(JSON.stringify({ text: "from the server" }));
    else res.end("RIFFsound");
  });
  http.on("upgrade", (req, sock) => {
    s.heads.push([req.url, req.headers]);
    const accept = createHash("sha1")
      .update(`${req.headers["sec-websocket-key"]}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`)
      .digest("base64");
    sock.write(
      `HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`,
    );
    s.send = (x) => {
      const b = Buffer.from(JSON.stringify(x));
      const h =
        b.length < 126
          ? Buffer.from([129, b.length])
          : Buffer.from([129, 126, b.length >> 8, b.length & 255]);
      sock.write(Buffer.concat([h, b]));
    };
    let buf = Buffer.alloc(0);
    sock.on("error", () => {});
    sock.on("end", () => (s.closed = true));
    sock.on("data", (d) => {
      buf = Buffer.concat([buf, d]);
      while (buf.length >= 6) {
        let n = buf[1] & 127;
        let at = 2;
        if (n === 126) {
          n = buf.readUInt16BE(2);
          at = 4;
        }
        if (buf.length < at + 4 + n) return;
        const mask = buf.subarray(at, at + 4);
        const text = Buffer.from(
          buf.subarray(at + 4, at + 4 + n).map((x, k) => x ^ mask[k % 4]),
        ).toString();
        buf = buf.subarray(at + 4 + n);
        const m = JSON.parse(text);
        s.got.push(m);
        on?.(m, s);
      }
    });
  });
  http.listen(0, "127.0.0.1");
  await once(http, "listening");
  t.after(() => {
    http.closeAllConnections();
    http.close();
  });
  s.url = `http://127.0.0.1:${http.address().port}/v1`;
  return s;
}
const provider = (l, url) => {
  const at = join(l.root, "config", "config.json");
  const c = JSON.parse(readFileSync(at, "utf8"));
  c.providers = { far: { url, key_env: "FAR_KEY" } };
  l.env.FAR_KEY = "sk-voice";
  writeFileSync(at, JSON.stringify(c));
};

test("live.model takes each model omp names there, to the provider it is from", async (t) => {
  for (const [name, model] of [
    ["openai/gpt-live-1.1", "gpt-live-1.1"],
    ["xai/grok-voice-3.0", "grok-voice-3.0"],
  ]) {
    const far = await server(t);
    const l = await sound(t, {}, []);
    const at = join(l.root, "config", "config.json");
    const c = JSON.parse(readFileSync(at, "utf8"));
    c.providers = { [name.split("/")[0]]: { url: far.url, key_env: "FAR_KEY" } };
    c.live = { model: name };
    l.env.FAR_KEY = "sk-voice";
    writeFileSync(at, JSON.stringify(c));
    const s = await typing(t, l, ...chat(l));
    await s.see(/›/);
    s.type("/live\r");
    await until(() => far.heads.length, `a call for ${name}`);
    assert.equal(far.heads[0][0], `/v1/realtime?model=${model}`);
  }
});

test("a server writes down speech and reads aloud", async (t) => {
  const far = await server(t);
  const l = await sound(t, {
    transcribe: "",
    listener: "far/scribe",
    speaker: "far/reader",
    language: "en",
  });
  provider(l, far.url);
  const s = await typing(t, l, ...chat(l));
  await s.see(/›/);
  s.type("/dictate\r");
  await s.see(/› from the server/);
  const [, heads, form] = far.forms[0];
  assert.equal(heads.authorization, "Bearer sk-voice");
  assert.match(form, /name="model"\r\n\r\nscribe[^]*name="language"\r\n\r\nen/);
  assert.match(form, /RIFF/);
  assert.equal((await run(l, ["say", "hi", "--voice", "ash"])).code, 0);
  const spoken = far.forms.find((f) => f[0].endsWith("/audio/speech"));
  assert.deepEqual(JSON.parse(spoken[2]), {
    model: "reader",
    input: "hi",
    voice: "ash",
    response_format: "wav",
    speed: 1,
  });
  assert.match(readFileSync(l.played, "latin1"), /RIFFsound/);
  assert.equal((await run(l, ["say", "hi", "--model", "far/other"])).code, 0);
  const last = far.forms.filter((f) => f[0].endsWith("/audio/speech")).at(-1);
  assert.equal(JSON.parse(last[2]).model, "other");
});

test("/live talks, gives work to the chat, and can be spoken over", async (t) => {
  const pcm = Buffer.alloc(48_000, 7).toString("base64");
  const far = await server(t, (m, s) => {
    if (m.type === "session.update") {
      s.send({ type: "response.output_audio.delta", item_id: "i1", delta: pcm });
      s.send({ type: "response.output_audio_transcript.done", transcript: "Good morning." });
    }
    if (m.type === "conversation.item.create")
      s.send({
        type: "response.output_audio_transcript.done",
        transcript: `It said ${m.item.output}`,
      });
  });
  const l = await sound(t, { live: "far/talker", headphones: true }, [
    { say: "there are 3 files" },
  ]);
  provider(l, far.url);
  const s = await typing(t, l, ...chat(l));
  await s.see(/›/);
  s.type("/live\r");
  await s.see(/● VOICE · voice: Good morning\./);
  assert.equal(far.heads[0][0], "/v1/realtime?model=talker");
  assert.equal(far.heads[0][1].authorization, "Bearer sk-voice");
  const first = far.got[0].session;
  assert.equal(first.tools[0].name, "work");
  assert.equal(first.audio.input.format.rate, 24_000);
  await until(
    () => far.got.some((m) => m.type === "input_audio_buffer.append"),
    "sound from the microphone",
  );
  await until(
    () => existsSync(l.played) && readFileSync(l.played).length >= 48_000,
    "sound played",
  );
  // The person speaks over an answer that is still being heard.
  far.send({ type: "response.output_audio.delta", item_id: "i2", delta: pcm });
  far.send({ type: "input_audio_buffer.speech_started" });
  const cut = await until(
    () => far.got.find((m) => m.type === "conversation.item.truncate"),
    "it is cut off",
  );
  assert.ok(cut.item_id === "i2" && cut.audio_end_ms < 1000);
  far.send({
    type: "conversation.item.input_audio_transcription.completed",
    transcript: "How many files?",
  });
  await s.see(/you: How many files\?/);
  far.send({
    type: "response.output_item.done",
    item: {
      type: "function_call",
      name: "work",
      call_id: "c1",
      arguments: '{"request":"count the files"}',
    },
  });
  await until(() => l.asked.length > 0, "the chat does it");
  assert.match(l.asked[0].body.messages.at(-1).content, /count the files/);
  await s.see(/It said there are 3 files/);
  assert.equal(far.got.find((m) => m.type === "conversation.item.create").item.call_id, "c1");
  assert.equal(
    far.got.at(-1).type === "response.create" || far.got.some((m) => m.type === "response.create"),
    true,
  );
  s.type("\u000c");
  await until(() => far.closed, "Ctrl-L ends it");
});

test("a voice at an address of its own must prove who it is", async (t) => {
  const l = await sound(t, { live: "far/talker" });
  const key = join(l.root, "k.pem");
  const cert = join(l.root, "c.pem");
  const made = spawn(
    "openssl",
    [
      "req",
      "-x509",
      "-newkey",
      "rsa:2048",
      "-nodes",
      "-keyout",
      key,
      "-out",
      cert,
      "-days",
      "2",
      "-subj",
      "/CN=localhost",
      "-addext",
      "subjectAltName=DNS:localhost",
    ],
    { stdio: "ignore" },
  );
  assert.equal((await once(made, "close"))[0], 0);
  const { createServer: secure } = await import("node:https");
  const seen = [];
  const door = secure({ key: readFileSync(key), cert: readFileSync(cert) });
  door.on("upgrade", (req, sock) => {
    seen.push(req.headers.authorization);
    const accept = createHash("sha1")
      .update(`${req.headers["sec-websocket-key"]}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`)
      .digest("base64");
    sock.write(
      `HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`,
    );
    const b = Buffer.from(
      '{"type":"response.output_audio_transcript.done","transcript":"over TLS"}',
    );
    sock.write(Buffer.concat([Buffer.from([129, b.length]), b]));
  });
  door.listen(0, "127.0.0.1");
  await once(door, "listening");
  t.after(() => {
    door.closeAllConnections();
    door.close();
  });
  provider(l, `https://localhost:${door.address().port}/v1`);
  const s = await typing(t, l, ...chat(l));
  await s.see(/›/);
  s.type("/live\r");
  await s.see(/○ voice · localhost:\d+ is not who it says/);
  assert.deepEqual(seen, [], "the key is not sent to it");
  l.env.SSL_CERT_FILE = cert;
  const again = await typing(t, l, ...chat(l));
  await again.see(/›/);
  again.type("/live\r");
  await again.see(/● VOICE · voice: over TLS/);
  assert.deepEqual(seen, ["Bearer sk-voice"]);
});

test("agent voice fetches a model for whisper-cli and tells what is here", async (t) => {
  const files = createServer((req, res) =>
    res.end(req.url.includes("tiny") ? "lmggmodel" : "<html>no</html>"),
  );
  files.listen(0, "127.0.0.1");
  await once(files, "listening");
  t.after(() => files.close());
  const l = await sound(t, { transcribe: "" });
  const env = { AGENT_WHISPER_FROM: `http://127.0.0.1:${files.address().port}` };
  assert.match((await run(l, ["voice"])).out, /listens +nothing/);
  assert.notEqual((await run(l, ["voice", "get", "../x"], env)).code, 0);
  assert.match((await run(l, ["voice", "get", "base"], env)).err, /no model of whisper\.cpp/);
  assert.equal((await run(l, ["voice", "get", "tiny"], env)).code, 0);
  const whisper = join(l.root, "bin", "whisper-cli");
  writeFileSync(whisper, '#!/bin/sh\necho " heard with $2 $9"\n');
  chmodSync(whisper, 0o755);
  l.env.PATH = `${join(l.root, "bin")}:${process.env.PATH}`;
  l.env.PI_TINY_DEVICE = "cpu";
  assert.match((await run(l, ["voice"])).out, /listens .*ggml-tiny\.bin[^]*✓ whisper\/tiny/);
  const s = await typing(t, l, ...chat(l));
  await s.see(/›/);
  s.type("/dictate\r");
  await s.see(/heard with .*ggml-tiny\.bin -ng/);
});

test("an extension starts a live voice on a connection of its own", async (t) => {
  const far = await server(t, (m, s) => {
    if (m.type === "session.update") {
      s.send({
        type: "conversation.item.input_audio_transcription.completed",
        transcript: "How many files?",
      });
      s.send({
        type: "response.output_item.done",
        item: {
          type: "function_call",
          name: "work",
          call_id: "c1",
          arguments: '{"request":"count the files"}',
        },
      });
    }
    if (m.type === "conversation.item.create")
      s.send({
        type: "response.output_audio_transcript.done",
        transcript: `It said ${m.item.output}`,
      });
  });
  const l = await sound(t, { live: "far/talker" }, [{ say: "there are 3 files" }]);
  provider(l, far.url);
  const log = join(l.root, "log");
  writeFileSync(
    join(l.root, "call.mjs"),
    `import { appendFileSync } from "node:fs";
const note = (x) => appendFileSync(${JSON.stringify(log)}, JSON.stringify(x) + "\\n");
let live;
export default (pi) => {
  pi.registerCommand("call", { handler: async (args, ctx) => {
    try {
      live = await ctx.startLive({ sdpOffer: args === "none" ? "" : "v=0 offer", voice: "alto", instructions: "Be kind.",
        onPhase: (phase) => note({ phase }), onTranscript: (transcript) => note({ transcript }),
        onEnd: (e) => note({ end: e?.message ?? null }) });
      note({ answer: live.sdpAnswer });
    } catch (e) { note({ failed: e.message }); }
  } });
  pi.registerCommand("hang", { handler: async () => { await live.stop(); note({ hung: true }); } });
};
`,
  );
  const s = await typing(t, l, ...chat(l), "-e", join(l.root, "call.mjs"));
  const seen = () => (existsSync(log) ? readFileSync(log, "utf8") : "");
  await s.see(/›/);
  s.type("/call none\r");
  await until(() => seen().includes("failed"), "an empty offer is refused");
  assert.match(seen(), /\{"end":"there is no sdpOffer"\}\n\{"failed":"there is no sdpOffer"\}/);
  writeFileSync(log, "");
  s.type("/call\r");
  await until(() => seen().includes('"answer"'), `the answer: ${seen()}`);
  assert.match(seen(), /\{"answer":"v=0 answer/);
  const [url, heads, body] = far.forms.find((f) => f[0].includes("/realtime/calls"));
  assert.equal(url, "/v1/realtime/calls?model=talker");
  assert.equal(heads.authorization, "Bearer sk-voice");
  assert.equal(body, "v=0 offer");
  assert.equal(far.heads[0][0], "/v1/realtime?call_id=rtc_1");
  const first = far.got[0].session;
  assert.equal(first.audio.output.voice, "alto");
  assert.match(first.instructions, /Be kind\./);
  await until(() => seen().includes("It said there are 3 files"), `the work: ${seen()}`);
  assert.match(l.asked[0].body.messages.at(-1).content, /count the files/);
  assert.match(seen(), /"phase":"working"/);
  assert.match(seen(), /"transcript":\{"role":"user","text":"How many files\?"\}/);
  s.type("/hang\r");
  await until(() => seen().includes('"hung"'), `it hangs up: ${seen()}`);
  assert.equal(seen().match(/"end"/g).length, 1);
  assert.match(seen(), /\{"end":null\}/);
  await until(() => far.closed, "the control socket closes");
});

test("speech.mode says which of a turn's messages are read aloud", async (t) => {
  for (const [mode, heardFirst] of [
    ["assistant", true],
    ["yield", false],
  ]) {
    const l = await sound(t, { say: 'cat "$TEXT_FILE" >> "$OUT"', aloud: true }, [
      { say: "Looking first.", calls: [["bash", { command: "true" }]] },
      { say: "All done." },
    ]);
    const file = join(l.root, "config", "config.json");
    const set = JSON.parse(readFileSync(file, "utf8"));
    writeFileSync(file, JSON.stringify({ ...set, speech: { mode } }));
    const s = await typing(t, l, ...chat(l));
    await s.see(/›/);
    s.type("go\r");
    const heard = () => (existsSync(l.played) ? readFileSync(l.played, "utf8") : "");
    await until(() => heard().includes("All done."), "the answer aloud");
    assert.equal(heard().includes("Looking first."), heardFirst, mode);
  }
});

test("speech is read as it streams, a sentence at a time, before the turn is over", async (t) => {
  const l = await sound(t, { say: 'cat "$TEXT_FILE" >> "$OUT"; echo >> "$OUT"', aloud: true }, [
    { say: "Here is the first.", calls: [["bash", { command: "sleep 8" }]] },
    { say: "```\nsecret code\n```\nThen the second." },
  ]);
  const s = await typing(t, l, ...chat(l));
  await s.see(/›/);
  s.type("go\r");
  const heard = () => (existsSync(l.played) ? readFileSync(l.played, "utf8") : "");
  await until(() => heard().includes("Here is the first."), "the first sentence aloud");
  assert.equal(l.asked.length, 1, "it was read while the turn's command still ran");
  await until(() => heard().includes("Then the second."), "the rest aloud");
  assert.equal(heard().match(/first/g).length, 1, heard());
  assert.doesNotMatch(heard(), /secret/);
});

test("speech.mode yield and speech.enhanced go out a sentence at a time", async (t) => {
  const l = await sound(t, { say: 'echo "[$(cat "$TEXT_FILE")]" >> "$OUT"', aloud: true }, [
    { say: "Not this.", calls: [["bash", { command: "true" }]] },
    { say: "One here. Two here." },
    { say: "First said." },
    { say: "Second said." },
  ]);
  const file = join(l.root, "config", "config.json");
  const set = JSON.parse(readFileSync(file, "utf8"));
  writeFileSync(file, JSON.stringify({ ...set, speech: { mode: "yield", enhanced: true } }));
  const s = await typing(t, l, ...chat(l));
  await s.see(/›/);
  s.type("go\r");
  const heard = () => (existsSync(l.played) ? readFileSync(l.played, "utf8") : "");
  await until(() => heard().includes("[Second said.]"), "both sentences aloud");
  assert.equal(heard(), "[First said.]\n[Second said.]\n");
  assert.match(l.asked[2].body.messages.at(-1).content, /spoken prose[^]*One here\./);
  assert.match(l.asked[3].body.messages.at(-1).content, /Two here\./);
});

test("agent say speaks as tts.localVoice and tts.localSpeed say, the speed kept within bounds", async (t) => {
  const l = await sound(t, { say: 'echo "$VOICE $SPEED" > "$OUT"' });
  const file = join(l.root, "config", "config.json");
  const set = JSON.parse(readFileSync(file, "utf8"));
  writeFileSync(file, JSON.stringify({ ...set, tts: { localVoice: "nora", localSpeed: 3 } }));
  const r = await run(l, ["say", "hi"]);
  assert.equal(r.code, 0, r.err);
  assert.equal(readFileSync(l.played, "utf8"), "nora 1.30\n");
  // omp's `speech.speed` stands for it, within the same bounds.
  writeFileSync(
    file,
    JSON.stringify({ ...set, voice: { ...set.voice, voice: "nora", speed: 0.1 } }),
  );
  const low = await run(l, ["say", "hi"]);
  assert.equal(low.code, 0, low.err);
  assert.equal(readFileSync(l.played, "utf8"), "nora 1.30\nnora 0.80\n");
});

test("speech.voice and speech.speed read the answers", async (t) => {
  const l = await sound(t, { say: 'echo "$VOICE $SPEED" > "$OUT"', aloud: true }, [
    { say: "All done." },
  ]);
  const file = join(l.root, "config", "config.json");
  const set = JSON.parse(readFileSync(file, "utf8"));
  writeFileSync(file, JSON.stringify({ ...set, speech: { voice: "nora", speed: 3 } }));
  const s = await typing(t, l, ...chat(l));
  await s.see(/›/);
  s.type("go\r");
  const heard = () => (existsSync(l.played) ? readFileSync(l.played, "utf8") : "");
  await until(() => heard().includes("nora 1.30"), "the answer aloud");
});

test("stt.language and stt.submitTrigger work under omp's names", async (t) => {
  const far = await server(t);
  const l = await sound(t, { transcribe: "", listener: "far/scribe", hold: true });
  provider(l, far.url);
  const file = join(l.root, "config", "config.json");
  const set = JSON.parse(readFileSync(file, "utf8"));
  writeFileSync(
    file,
    JSON.stringify({ ...set, stt: { language: "fr", submitTrigger: "release" } }),
  );
  const s = await typing(t, l, ...chat(l));
  await s.see(/›/);
  for (let k = 0; k < 90; k += 1) {
    s.type(" ");
    await wait(35);
  }
  await until(() => l.asked.length > 0, "sent at release");
  assert.match(far.forms[0][2], /name="language"\r\n\r\nfr/);
});

test("live.idleStopMinutes ends a quiet call", async (t) => {
  const far = await server(t);
  const l = await sound(t, { live: "far/talker", headphones: true }, []);
  provider(l, far.url);
  const file = join(l.root, "config", "config.json");
  const set = JSON.parse(readFileSync(file, "utf8"));
  writeFileSync(file, JSON.stringify({ ...set, live: { idleStopMinutes: 0.02 } }));
  l.env.PARTS = "s0.2";
  const s = await typing(t, l, ...chat(l));
  await s.see(/›/);
  s.type("/live\r");
  await until(() => far.closed, "the quiet call ends");
});

test("live.endpoint and live.apiKey take the call to a server of one's own", async (t) => {
  const far = await server(t);
  const l = await sound(t, { headphones: true }, []);
  const file = join(l.root, "config", "config.json");
  const set = JSON.parse(readFileSync(file, "utf8"));
  writeFileSync(
    file,
    JSON.stringify({ ...set, live: { endpoint: far.url, apiKey: "LIVE_KEY", model: "talker" } }),
  );
  l.env.LIVE_KEY = "sk-own";
  const s = await typing(t, l, ...chat(l));
  await s.see(/›/);
  s.type("/live\r");
  await until(() => far.heads.length > 0, "a call");
  assert.match(far.heads[0][0], /\/realtime\?model=/);
  assert.equal(far.heads[0][1].authorization, "Bearer sk-own");
  s.type("\u000c");
});

test("a live.apiKey of !command is what the command prints", async (t) => {
  const far = await server(t);
  const l = await sound(t, { headphones: true }, []);
  const file = join(l.root, "config", "config.json");
  const set = JSON.parse(readFileSync(file, "utf8"));
  const live = { endpoint: far.url, apiKey: "!echo sk-printed", model: "talker" };
  writeFileSync(file, JSON.stringify({ ...set, live }));
  const s = await typing(t, l, ...chat(l));
  await s.see(/›/);
  s.type("/live\r");
  await until(() => far.heads.length > 0, "a call");
  assert.equal(far.heads[0][1].authorization, "Bearer sk-printed");
  s.type("\u000c");
});

test("a key of one's own for app.stt.pushToTalk is held to dictate", async (t) => {
  const l = await sound(t, { hold: true, submit: "release-complete" });
  writeFileSync(join(l.root, "config", "keybindings.yml"), "app.stt.pushToTalk: ctrl+space\n");
  const s = await typing(t, l, ...chat(l));
  await s.see(/›/);
  s.type("ask ");
  await wait(300);
  for (let k = 0; k < 90; k += 1) {
    s.type("\0");
    await wait(35);
  }
  await until(() => l.asked.length > 0, "a question at release");
  assert.match(l.asked[0].body.messages.at(-1).content, /ask +Hello there, general Kenobi\./);
});

test("stt.enabled off refuses dictation", async (t) => {
  const l = await sound(t);
  const file = join(l.root, "config", "config.json");
  const set = JSON.parse(readFileSync(file, "utf8"));
  writeFileSync(file, JSON.stringify({ ...set, stt: { enabled: false } }));
  const s = await typing(t, l, ...chat(l));
  await s.see(/›/);
  s.type("/dictate\r");
  await s.see(/dictation is off: stt\.enabled/);
});

test("a live call takes the speaker, the filters and the wake lock asked for", async (t) => {
  const far = await server(t);
  const l = await sound(t, { live: "far/talker", record: "", play: "" });
  provider(l, far.url);
  const at = join(l.root, "config", "config.json");
  const c = JSON.parse(readFileSync(at, "utf8"));
  c.live = {
    outputDevice: "hw:7",
    noiseSuppression: true,
    autoGain: true,
    sleepPrevention: "idle",
  };
  writeFileSync(at, JSON.stringify(c));
  // Stand-ins that write down how they were started.
  const started = join(l.root, "started");
  for (const name of ["ffmpeg", "aplay", "systemd-inhibit"]) {
    writeFileSync(
      join(l.root, "bin", name),
      `#!/bin/sh\necho "${name} $*" >> ${started}\nexec sleep 3\n`,
      { mode: 0o755 },
    );
  }
  l.env.PATH = `${join(l.root, "bin")}:${process.env.PATH}`;
  const s = await typing(t, l, ...chat(l));
  await s.see(/›/);
  s.type("/live\r");
  const said = await until(() => {
    const all = existsSync(started) ? readFileSync(started, "utf8") : "";
    return ["ffmpeg", "aplay", "systemd-inhibit"].every((n) => all.includes(n)) && all;
  }, "all three were started");
  assert.match(said, /ffmpeg .*-af afftdn,dynaudnorm/);
  assert.match(said, /aplay -q -D hw:7 /);
  assert.match(said, /systemd-inhibit --what=idle /);
  s.type("\u000c");
});

// A second browser, out of sight, stands in for the server's end of the call.
async function answerer(t) {
  const dir = mkdtempSync(join(tmpdir(), "answerer-"));
  const browser = spawn(
    "chromium",
    [
      "--headless=new",
      "--remote-debugging-port=0",
      `--user-data-dir=${dir}`,
      "--no-first-run",
      "--disable-features=WebRtcHideLocalIpsWithMdns",
      "--autoplay-policy=no-user-gesture-required",
      "about:blank",
    ],
    { stdio: "ignore" },
  );
  t.after(async () => {
    const gone = new Promise((done) => browser.on("exit", done));
    browser.kill();
    await gone;
  });
  const file = join(dir, "DevToolsActivePort");
  await until(() => existsSync(file) && readFileSync(file, "utf8").includes("\n"), "its port");
  const [port] = readFileSync(file, "utf8").split("\n");
  const tabs = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  const socket = new WebSocket(tabs.find((x) => x.type === "page").webSocketDebuggerUrl);
  await new Promise((done) => socket.addEventListener("open", done));
  const waiting = new Map();
  let sent = 0;
  socket.addEventListener("message", (e) => {
    const m = JSON.parse(e.data);
    waiting.get(m.id)?.(m.result?.result?.value);
  });
  return (expression) =>
    new Promise((done) => {
      waiting.set(++sent, done);
      const params = { expression, awaitPromise: true, returnByValue: true };
      socket.send(JSON.stringify({ id: sent, method: "Runtime.evaluate", params }));
    });
}

const ANSWER = `(async (sdp) => {
  const pc = (window.pc = new RTCPeerConnection());
  await pc.setRemoteDescription({ type: "offer", sdp });
  await pc.setLocalDescription(await pc.createAnswer());
  await new Promise((done) => {
    if (pc.iceGatheringState === "complete") done();
    pc.onicegatheringstatechange = () => pc.iceGatheringState === "complete" && done();
    setTimeout(done, 2000);
  });
  return pc.localDescription.sdp;
})`;

const noChromium = spawnSync("chromium", ["--version"]).error && "needs chromium";

// Chrome takes the call for a server of one's own, and for any server where
// the echo is to be taken out.
for (const [asked, live] of [
  ["a server of one's own", (url) => ({ endpoint: url })],
  ["live.echoCancellation", () => ({ echoCancellation: true })],
]) {
  test(`/live with ${asked} carries the sound over WebRTC`, { skip: noChromium }, async (t) => {
    const run_there = await answerer(t);
    const far = await server(t);
    far.answer = (offer) => run_there(`${ANSWER}(${JSON.stringify(offer)})`);
    const l = await sound(t, { live: "far/talker", record: "", play: "" });
    provider(l, far.url);
    const at = join(l.root, "config", "config.json");
    const c = JSON.parse(readFileSync(at, "utf8"));
    c.live = live(far.url);
    c.browser = {
      args: ["--use-fake-device-for-media-stream", "--disable-features=WebRtcHideLocalIpsWithMdns"],
    };
    writeFileSync(at, JSON.stringify(c));
    const s = await typing(t, l, ...chat(l));
    await s.see(/›/);
    s.type("/live\r");
    await s.see(/listening, over WebRTC/);
    assert.equal(far.heads[0][0], "/v1/realtime?call_id=rtc_1");
    const heard = `window.pc.getStats().then((all) => [...all.values()].find((r) => r.type === "inbound-rtp")?.bytesReceived ?? 0)`;
    let bytes = 0;
    for (let k = 0; k < 100 && !bytes; k += 1) {
      await wait(100);
      bytes = await run_there(heard);
    }
    assert.ok(bytes > 0, "the microphone's sound arrives");
    s.type("\u000c");
  });
}

test("a host of the RPC protocol holds a live call of its own", async (t) => {
  const far = await server(t, (m, s) => {
    if (m.type === "session.update") {
      s.send({
        type: "conversation.item.input_audio_transcription.completed",
        transcript: "How many files?",
      });
      s.send({
        type: "response.output_item.done",
        item: {
          type: "function_call",
          name: "work",
          call_id: "c1",
          arguments: '{"request":"count the files"}',
        },
      });
    }
    if (m.type === "conversation.item.create")
      s.send({
        type: "response.output_audio_transcript.done",
        transcript: `It said ${m.item.output}`,
      });
  });
  const l = await sound(t, { live: "far/talker" }, [{ say: "there are 3 files" }]);
  provider(l, far.url);
  const c = rpc(t, l);
  await c.wait((f) => f.type === "ready");
  // The detached voice worker must follow the RPC session's state folder.
  await c.data("open_session", { sessionDir: join(l.root, "voice-thread") });
  assert.equal((await c.call("live_connect", { sdpOffer: "" })).success, false);
  const got = await c.data("live_connect", { sdpOffer: "v=0 offer", voice: "alto" });
  assert.equal(got.voice, "alto");
  assert.equal((await c.call("new_session")).code, "session_busy");
  assert.match(got.sdpAnswer, /^v=0 answer/u);
  await c.wait((f) => f.type === "live_transcript" && f.text === "It said there are 3 files");
  assert.match(l.asked[0].body.messages.at(-1).content, /count the files/u);
  const phases = c.frames.filter((f) => f.type === "live_phase").map((f) => f.phase);
  assert.deepEqual(phases.slice(0, 3), ["connecting", "listening", "working"]);
  assert.ok(c.frames.some((f) => f.type === "agent_end"));
  assert.deepEqual(await c.data("live_mute"), { muted: true });
  await c.data("live_stop");
  await c.wait((f) => f.type === "live_end");
  assert.equal((await c.call("live_mute")).success, false);
  assert.equal(await c.close(), 0, c.errors());
});

/** What the voice server has been sent of the microphone, from `from` on. */
const appended = (far, from = 0) =>
  far.got
    .filter((m) => m.type === "input_audio_buffer.append")
    .slice(from)
    .map((m) => Buffer.from(m.audio, "base64"));
const silent = (pieces) => pieces.every((p) => p.every((b) => b === 0));

test("live_start of the RPC protocol talks on this computer, and mute sends silence", async (t) => {
  const far = await server(t, (m, s) => {
    if (m.type === "session.update")
      s.send({ type: "response.output_audio_transcript.done", transcript: "Good morning." });
  });
  const l = await sound(t, { live: "far/talker", headphones: true }, []);
  provider(l, far.url);
  l.env.PARTS = "v600";
  const c = rpc(t, l);
  await c.wait((f) => f.type === "ready");
  await c.data("live_start");
  await c.wait((f) => f.type === "live_transcript" && f.text === "Good morning.");
  assert.equal(far.heads[0][0], "/v1/realtime?model=talker");
  assert.equal(far.got[0].session.audio.input.format.rate, 24_000);
  await until(() => appended(far).length > 3, "sound from the microphone");
  assert.ok(!silent(appended(far)));
  assert.equal((await c.call("live_start")).success, false, "one at a time");
  assert.equal((await c.call("live_connect", { sdpOffer: "v=0" })).success, false);
  assert.deepEqual(await c.data("live_mute", { muted: true }), { muted: true });
  await wait(500);
  const from = appended(far).length;
  await until(() => appended(far).length > from + 20, "it goes on sending while muted");
  assert.ok(silent(appended(far, from)), "nothing but silence goes out");
  await c.data("live_mute", { muted: false });
  await wait(500);
  const back = appended(far).length;
  await until(() => appended(far).length > back + 3, "sound again");
  assert.ok(!silent(appended(far, back)));
  await c.data("live_stop");
  await c.wait((f) => f.type === "live_end");
  await until(() => far.closed, "the socket closes");
  assert.equal(await c.close(), 0, c.errors());
});

test(
  "live_start over a server of one's own mutes the browser's microphone",
  { skip: noChromium },
  async (t) => {
    const run_there = await answerer(t);
    const far = await server(t);
    // What arrives is played there, so that its loudness is counted.
    const playing = ANSWER.replace(
      "await pc.setRemoteDescription",
      `pc.ontrack = (event) => {
    window.played = new Audio();
    window.played.srcObject = new MediaStream([event.track]);
    window.played.play();
  };
  await pc.setRemoteDescription`,
    );
    far.answer = (offer) => run_there(`${playing}(${JSON.stringify(offer)})`);
    const l = await sound(t, { live: "far/talker", record: "", play: "" });
    provider(l, far.url);
    const at = join(l.root, "config", "config.json");
    const set = JSON.parse(readFileSync(at, "utf8"));
    set.live = { endpoint: far.url };
    set.browser = {
      args: ["--use-fake-device-for-media-stream", "--disable-features=WebRtcHideLocalIpsWithMdns"],
    };
    writeFileSync(at, JSON.stringify(set));
    const c = rpc(t, l);
    await c.wait((f) => f.type === "ready");
    await c.data("live_start");
    const energy = `window.pc.getStats().then((all) => [...all.values()].find((r) => r.type === "inbound-rtp" && r.kind === "audio")?.totalAudioEnergy ?? 0)`;
    const grows = async () => {
      const before = await run_there(energy);
      await wait(2500);
      return (await run_there(energy)) - before;
    };
    let heard = 0;
    for (let k = 0; k < 100 && !heard; k += 1) {
      await wait(100);
      heard = await run_there(energy);
    }
    assert.ok(heard > 0, "the microphone's sound arrives");
    assert.ok((await grows()) > 1e-4);
    await c.data("live_mute", { muted: true });
    await wait(1000);
    const still = await grows();
    assert.ok(still < 1e-6, `muted, and yet ${still}`);
    await c.data("live_mute", { muted: false });
    await wait(1000);
    assert.ok((await grows()) > 1e-4);
    await c.data("live_stop");
    await c.wait((f) => f.type === "live_end");
    assert.equal(await c.close(), 0, c.errors());
  },
);

test("say --model with a local name speaks with the system's voice, and says so", async (t) => {
  if (process.platform !== "linux") return t.skip("the stand-in is espeak-ng");
  const l = await sound(t, {});
  const bin = join(l.root, "speech");
  mkdirSync(bin);
  const log = join(l.root, "espeak.log");
  const script = `#!/bin/sh\necho "$@" >> ${log}\nwhile [ $# -gt 1 ]; do [ "$1" = -w ] && printf RIFF > "$2"; shift; done\n`;
  writeFileSync(join(bin, "espeak-ng"), script);
  chmodSync(join(bin, "espeak-ng"), 0o755);
  l.env.PATH = `${bin}:${l.env.PATH}`;
  const out = join(l.root, "said.wav");
  const words = ["say", "hi", "--model", "local/phonon-31m", "--voice", "harper", "-o", out];
  const r = await run(l, words);
  assert.equal(r.code, 0, r.err);
  assert.match(r.err, /no local\/phonon-31m here/);
  // omp's voice by the system's of the same sex and accent.
  assert.match(readFileSync(log, "utf8"), /-v en-us\+f1/);
});
