// A chat with a model that plays given steps, through a pipe or a terminal.
import { execFileSync, spawn } from "node:child_process";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { once } from "node:events";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import "./keychain-bench.mjs";

export const BIN = process.env.AGENT_BIN ?? resolve(import.meta.dirname, "agent");

// Keep fixture commits independent of the host's Git identity and signing setup.
export function fixtureGit(cwd, ...words) {
  const config = [
    "user.name=Fixture",
    "user.email=fixture@example.invalid",
    "commit.gpgSign=false",
  ];
  return execFileSync("git", [...config.flatMap((v) => ["-c", v]), ...words], {
    cwd,
    encoding: "utf8",
  }).trim();
}

export async function lab(t, steps) {
  const root = realpathSync(mkdtempSync(join(homedir(), ".agent-chat-test-")));
  // What works beside a chat may still write there.
  t.after(() => rmSync(root, { recursive: true, force: true, maxRetries: 20, retryDelay: 50 }));
  const src = join(root, "src");
  mkdirSync(src);
  writeFileSync(join(src, "greet.txt"), "hello\n");
  // Terminal fixtures display the branch before the first commit.
  fixtureGit(src, "init", "-q", "-b", "main");
  const asked = [];
  const requests = [];
  const server = createServer(async (req, res) => {
    requests.push([req.method, req.url]);
    if (req.url.endsWith("/key")) return res.end(JSON.stringify(steps.key ?? {}));
    if (req.url.endsWith("/models"))
      return res.end(JSON.stringify({ data: [{ id: "m" }, { id: "m-large" }] }));
    const body = JSON.parse((await req.setEncoding("utf8").toArray()).join(""));
    asked.push({ body, auth: req.headers.authorization });
    const next = steps[asked.length - 1] ?? { say: "ok" };
    // A step may answer by what it was asked.
    const step = typeof next === "function" ? next(body) : next;
    await step.meanwhile?.();
    if (step.status) return res.writeHead(step.status, step.headers).end(step.body ?? "no");
    if (!body.stream) {
      const message = { role: "assistant", content: step.say ?? "" };
      if (step.calls)
        message.tool_calls = step.calls.map(([name, args], index) => ({
          id: `c${index}`,
          type: "function",
          function: { name, arguments: JSON.stringify(args) },
        }));
      return res.end(JSON.stringify({ choices: [{ message, finish_reason: "stop" }] }));
    }
    res.writeHead(200, { "content-type": "text/event-stream", ...step.headers });
    const send = (delta, more = {}) =>
      `data: ${JSON.stringify({ choices: [{ index: 0, delta }], usage: null, ...more })}\n\n`;
    let out = ": keep-alive\n\n";
    if (step.think) out += send({ role: "assistant", reasoning_content: step.think });
    for (const piece of step.say?.match(/[^]{1,3}/gu) ?? []) out += send({ content: piece });
    for (const [index, [name, args]] of (step.calls ?? []).entries()) {
      out += send({
        tool_calls: [
          { index, id: `c${index}`, type: "function", function: { name, arguments: "" } },
        ],
      });
      for (const piece of JSON.stringify(args).match(/[^]{1,7}/gu))
        out += send({ tool_calls: [{ index, function: { arguments: piece } }] });
    }
    // What arrives piece by piece after the rest, to be seen while the answer is
    // on its way.
    const late = (step.later ?? []).map((content) => send({ content }));
    let done = "";
    if (!step.cut)
      done =
        send(
          {},
          {
            usage: {
              prompt_tokens: 100,
              completion_tokens: 7,
              prompt_cache_hit_tokens: step.cached ?? 60,
            },
          },
        ) + "data: [DONE]\n\n";
    if (late.length) late.push(late.pop() + done);
    else out += done;
    // Break it in the middle of characters and lines.
    const bytes = Buffer.from(out);
    for (let k = 0; k < bytes.length; k += 37) {
      res.write(bytes.subarray(k, k + 37));
      if (k % 370 === 0) await new Promise((r) => setTimeout(r, 1));
    }
    for (const part of late) {
      await new Promise((r) => setTimeout(r, step.wait ?? 1500));
      res.write(part);
    }
    if (step.hang) {
      await new Promise((r) => {
        res.on("close", r);
      });
      return;
    }
    res.end();
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  const url = `http://127.0.0.1:${server.address().port}/v1`;
  const env = {
    ...process.env,
    AGENT_CONFIG: join(root, "config"),
    AGENT_STATE: join(root, "state"),
    AGENT_API_KEY: "k-1",
    CODE_INDEX_DB: join(root, "index.sqlite"),
    TERN_PANE: "",
    // An Ollama of this computer is not part of the test.
    OLLAMA_HOST: "127.0.0.1:9",
    HSM_COMPANY_OS_NATIVE_GUARD_HOOK: "",
  };
  const words = (...more) => [
    "chat",
    src,
    ...(more.includes("--model") ? [] : ["--model", "m"]),
    ...(more.includes("--resume") ? [] : ["--url", url]),
    ...more,
  ];
  /** Sends lines through a pipe. */
  const pipe = async (input, ...more) => {
    const child = spawn(BIN, words(...more), { env, stdio: ["pipe", "pipe", "pipe"] });
    let out = "",
      err = "";
    child.stdout.setEncoding("utf8").on("data", (x) => {
      out += x;
    });
    child.stderr.setEncoding("utf8").on("data", (x) => {
      err += x;
    });
    child.stdin.end(input);
    const [code] = await once(child, "close");
    return { code, out, err };
  };
  /** Types in a real terminal: each step waits for some text, then sends keys. */
  const type = async (keys, ...more) => {
    const extra = typeof more.at(-1) === "object" ? more.pop() : {};
    const child = spawn("python3", ["-c", PTY, JSON.stringify(keys), BIN, ...words(...more)], {
      env: { ...env, TERM: "xterm-256color", ...extra },
    });
    let out = "",
      err = "";
    child.stdout.setEncoding("utf8").on("data", (x) => {
      out += x;
    });
    child.stderr.setEncoding("utf8").on("data", (x) => {
      err += x;
    });
    const [code] = await once(child, "close");
    return { code, out, err };
  };
  const state = () => readdirSync(join(root, "state")).filter((n) => n.startsWith("chat-"));
  return {
    root,
    src,
    url,
    env,
    asked,
    requests,
    pipe,
    type,
    state,
    talk: () =>
      readFileSync(join(root, "state", state()[0], "talk.jsonl"), "utf8")
        .trim()
        .split("\n")
        .map((l) => JSON.parse(l)),
  };
}

export const PTY = `
import fcntl,json,os,pty,select,struct,sys,termios,time
keys=json.loads(sys.argv[1]);pid,fd=pty.fork()
if pid==0: os.execv(sys.argv[2],sys.argv[2:])
fcntl.ioctl(fd,termios.TIOCSWINSZ,struct.pack("HHHH",24,60,0,0))
seen=b"";since=0;end=time.time()+25;due=None
while time.time()<end:
    at=seen.find(keys[0][0].encode(),since) if keys else -1
    if at>=0 and due is None:
        since=at+len(keys[0][0].encode());due=time.time()+(keys[0][2] if len(keys[0])>2 else .15)
    if due is not None and time.time()>=due:
        os.write(fd,keys.pop(0)[1].encode());due=None
    if select.select([fd],[],[],.05)[0]:
        try: d=os.read(fd,65536)
        except OSError: d=b""
        if not d: break
        seen+=d
else:
    os.kill(pid,9);sys.stderr.write("timed out waiting for "+repr(keys[:1]))
sys.stdout.buffer.write(seen);sys.stdout.flush();sys.exit(os.waitstatus_to_exitcode(os.waitpid(pid,0)[1])&255)
`;

const TYPED = `import fcntl,os,pty,select,struct,sys,termios
cols=int(os.environ.pop("BLOOD_TEST_COLUMNS","100"))
pid,fd=pty.fork()
if pid==0: os.execv(sys.argv[1],sys.argv[1:])
fcntl.ioctl(fd,termios.TIOCSWINSZ,struct.pack("HHHH",40,cols,0,0))
while True:
    r,_,_=select.select([fd,0],[],[])
    if 0 in r:
        d=os.read(0,65536)
        if d: os.write(fd,d)
        else: break
    if fd in r:
        try: d=os.read(fd,65536)
        except OSError: break
        if not d: break
        os.write(1,d)
`;

/** A chat in a terminal. `see` waits until the screen's text has something. */
export async function typing(t, l, ...args) {
  const child = spawn("python3", ["-c", TYPED, BIN, ...args], {
    cwd: l.src,
    env: { ...l.env, TERM: "xterm" },
  });
  t.after(() => child.kill());
  let out = "";
  child.stdout.setEncoding("utf8").on("data", (d) => (out += d));
  let from = 0;
  const s = {
    type(text) {
      from = out.length;
      child.stdin.write(text);
    },
    async see(what, why = String(what)) {
      for (let k = 0; k < 400; k += 1) {
        const m = what.exec(out.slice(from));
        if (m) return m;
        await new Promise((r) => {
          setTimeout(r, 25);
        });
      }
      return assert.fail(`never saw ${why} in ${JSON.stringify(out.slice(from).slice(-1500))}`);
    },
    all: () => out.slice(from),
  };
  return s;
}
