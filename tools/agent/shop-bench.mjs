// The tool server as an engine keeps it, called by hand.
import { execFileSync, spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";
import "./keychain-bench.mjs";

export const BIN = process.env.AGENT_BIN ?? resolve(import.meta.dirname, "agent");

/** A tool server that stays, as an engine keeps it for a turn. */
export function shop(t, more = [], env = {}) {
  const root = realpathSync(mkdtempSync(join(homedir(), ".agent-tools-")));
  const src = join(root, "src");
  for (const d of ["src", "desk", "desk/tmp"]) mkdirSync(join(root, d));
  execFileSync("git", ["init", "-q"], { cwd: src });
  const child = spawn(
    BIN,
    [
      "tools",
      "--root",
      src,
      "--scratch",
      join(root, "desk/tmp"),
      "--log",
      join(root, "desk/log.jsonl"),
      ...more,
    ],
    {
      stdio: ["pipe", "pipe", "inherit"],
      env: {
        ...process.env,
        AGENT_CONFIG: join(root, "config"),
        AGENT_STATE: join(root, "state"),
        CODE_INDEX_DB: join(root, "i.sqlite"),
        ...env,
      },
    },
  );
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  t.after(async () => {
    child.kill();
    await new Promise((r) => setTimeout(r, 300));
    rmSync(root, { recursive: true, force: true });
  });
  let id = 0;
  const raw = async (method, params) => {
    child.stdin.write(`${JSON.stringify({ id: ++id, method, params })}\n`);
    return JSON.parse((await lines.next()).value).result;
  };
  const call = async (name, args = {}) => {
    const r = await raw("tools/call", { name, arguments: args });
    return { bad: r.isError, text: r.content[0].text, part: r.content[0] };
  };
  const put = (name, text) => writeFileSync(join(src, name), text);
  return { root, src, child, raw, call, put, get: (name) => readFileSync(join(src, name), "utf8") };
}
