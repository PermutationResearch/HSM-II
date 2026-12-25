// A tool server with settings of its own, for the tools that reach outside files.
import { execFileSync, spawn } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  realpathSync,
  rmSync,
  renameSync,
  writeFileSync,
} from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";
import "./keychain-bench.mjs";

export const BIN = process.env.AGENT_BIN ?? resolve(import.meta.dirname, "agent");

export function server(t, more = [], { settings = {}, env = {} } = {}) {
  const root = realpathSync(mkdtempSync(join(homedir(), ".agent-hands-")));
  const src = join(root, "src");
  for (const d of ["src", "desk", "desk/tmp", "config"]) mkdirSync(join(root, d));
  writeFileSync(join(root, "config/config.json"), JSON.stringify(settings));
  execFileSync("git", ["init", "-q"], { cwd: src });
  const own = {
    ...process.env,
    AGENT_CONFIG: join(root, "config"),
    AGENT_STATE: join(root, "state"),
    CODE_INDEX_DB: join(root, "i.sqlite"),
    ...env,
  };
  const words = ["tools", "--root", src, "--scratch", join(root, "desk/tmp")];
  const child = spawn(BIN, [...words, "--log", join(root, "desk/log.jsonl"), ...more], {
    stdio: ["pipe", "pipe", "inherit"],
    env: own,
  });
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  t.after(async () => {
    child.kill();
    await new Promise((r) => setTimeout(r, 1000));
    rmSync(root, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
  });
  let id = 0;
  // A question no test answers would hold the call until its own time is up.
  const unanswered = (over) =>
    new Promise((_, fail) => {
      const desk = join(root, "desk");
      const since = new Map();
      const look = setInterval(() => {
        for (const name of readdirSync(desk)) {
          if (!name.startsWith("ask-") || !name.endsWith(".json") || answered.has(name)) continue;
          if (existsSync(join(desk, name.replace(".json", ".answer")))) continue;
          if (!since.has(name)) since.set(name, Date.now());
          else if (Date.now() - since.get(name) > 8_000) {
            const { text } = JSON.parse(readFileSync(join(desk, name), "utf8"));
            clearInterval(look);
            child.kill();
            fail(new Error(`the program asked something no test answers: ${text}`));
          }
        }
      }, 500);
      over.finally(() => clearInterval(look)).catch(() => {});
    });
  const raw = async (method, params) => {
    child.stdin.write(`${JSON.stringify({ id: ++id, method, params })}\n`);
    const line = lines.next();
    return JSON.parse((await Promise.race([line, unanswered(line)])).value).result;
  };
  const call = async (name, args = {}) => {
    const r = await raw("tools/call", { name, arguments: args });
    return {
      bad: r.isError,
      text: r.content.find((x) => x.type === "text")?.text ?? "",
      part: r.content[0],
    };
  };
  /** Waits for the next question to the person, answers it, and gives it back. */
  // A question may lie there for a moment after its answer was taken.
  const answered = new Set();
  const answer = async (said) => {
    const desk = join(root, "desk");
    for (let k = 0; k < 200; k++) {
      const name = readdirSync(desk).find(
        (n) => n.startsWith("ask-") && n.endsWith(".json") && !answered.has(n),
      );
      if (name && !existsSync(join(desk, name.replace(".json", ".answer")))) {
        const text = JSON.parse(readFileSync(join(desk, name), "utf8")).text;
        // In one step, as the chat does: a half-written answer reads as "no".
        writeFileSync(join(desk, "answer.new"), said);
        renameSync(join(desk, "answer.new"), join(desk, name.replace(".json", ".answer")));
        answered.add(name);
        return text;
      }
      await new Promise((r) => setTimeout(r, 100));
    }
    return "";
  };
  return { root, src, env: own, child, raw, call, answer };
}
