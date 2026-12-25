// A client of omp's RPC mode written from omp's rpc.md alone, for the tests.
import { spawn } from "node:child_process";
import assert from "node:assert/strict";
import { BIN } from "./chat-bench.mjs";

/** `omp --mode rpc ...`, with our program in omp's place. */
export function rpc(t, l, args = [], mode = "rpc") {
  // A chat gone on has its model already.
  const fresh = args.includes("--resume") ? [] : ["--model", "m", "--url", l.url];
  const words = ["chat", "--mode", mode, ...fresh, ...args, l.src];
  const child = spawn(BIN, words, { env: l.env, cwd: l.src });
  const frames = [];
  const chunks = new Map();
  let waiting = [];
  let rest = "";
  let err = "";
  const take = (frame) => {
    if (frame.type === "rpc_chunk") {
      const got = chunks.get(frame.chunkId) ?? [];
      assert.equal(frame.index, got.length, "chunks come in order");
      got.push(Buffer.from(frame.data, "base64"));
      chunks.set(frame.chunkId, got);
      if (got.length < frame.count) return;
      const all = Buffer.concat(got);
      assert.equal(all.length, frame.byteLength);
      chunks.delete(frame.chunkId);
      take(JSON.parse(all.toString("utf8")));
      return;
    }
    frames.push(frame);
    waiting = waiting.filter((w) => !w(frame));
  };
  child.stdout.setEncoding("utf8");
  child.stdout.on("data", (data) => {
    rest += data;
    const lines = rest.split("\n");
    rest = lines.pop();
    for (const line of lines) if (line) take(JSON.parse(line));
  });
  child.stderr.on("data", (data) => (err += data));
  const exit = new Promise((done) => child.on("close", done));
  child.on("close", (code) => {
    for (const w of waiting) w(undefined, new Error(`it ended with ${code}\n${err}`));
    waiting = [];
  });
  t.after(() => child.kill());
  let next = 0;
  const client = {
    frames,
    errors: () => err,
    /** The first frame, seen or to come, that `want` takes. */
    wait(want, from = 0) {
      const seen = frames.slice(from).find(want);
      if (seen) return Promise.resolve(seen);
      return new Promise((done, fail) => {
        const why = () => `no such frame\n${JSON.stringify(frames).slice(-3000)}\n${err}`;
        const late = setTimeout(() => fail(new Error(why())), 20_000);
        const look = (frame, ended) => {
          if (!ended && !want(frame)) return false;
          clearTimeout(late);
          if (ended) fail(new Error(`${ended.message}\n${why()}`));
          else done(frame);
          return true;
        };
        if (child.exitCode !== null) look(undefined, new Error(`it ended with ${child.exitCode}`));
        else waiting.push(look);
      });
    },
    send(frame) {
      child.stdin.write(`${typeof frame === "string" ? frame : JSON.stringify(frame)}\n`);
    },
    /** A command and its response. */
    call(type, fields = {}) {
      const id = `req_${++next}`;
      const from = frames.length;
      client.send({ id, type, ...fields });
      return client.wait((f) => f.type === "response" && f.id === id, from);
    },
    async data(type, fields) {
      const r = await client.call(type, fields);
      assert.equal(r.success, true, `${type}: ${r.error}`);
      assert.equal(r.command, type);
      return r.data;
    },
    /** A prompt, and the `prompt_result` that ends it. */
    async prompt(message, fields = {}) {
      const r = await client.call("prompt", { message, ...fields });
      assert.equal(r.success, true, r.error);
      return client.wait((f) => f.type === "prompt_result" && f.id === r.id);
    },
    close() {
      child.stdin.end();
      return new Promise((done, fail) => {
        const late = setTimeout(
          () => fail(new Error(`it did not exit\n${JSON.stringify(frames).slice(-3000)}\n${err}`)),
          20_000,
        );
        exit.then((code) => (clearTimeout(late), done(code)));
      });
    },
  };
  return client;
}
