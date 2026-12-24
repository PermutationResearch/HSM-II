// omp's `token`, `render-system` and `auth`, and the slash commands /name,
// /reload, /sitrep and /ultrafast.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { once } from "node:events";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { homedir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { BIN } from "./shop-bench.mjs";

async function lab(t) {
  const got = [];
  const server = createServer(async (req, res) => {
    const text = (await req.setEncoding("utf8").toArray()).join("");
    got.push(JSON.parse(text));
    res.setHeader("content-type", "text/event-stream");
    res.end(
      `data: ${JSON.stringify({ choices: [{ delta: { content: "noted" }, finish_reason: "stop" }] })}\n\ndata: [DONE]\n\n`,
    );
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  const root = realpathSync(mkdtempSync(join(homedir(), ".agent-cmds-")));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const work = join(root, "work");
  mkdirSync(join(work, ".agent/commands"), { recursive: true });
  writeFileSync(join(work, "AGENTS.md"), "RULE-OF-THE-PROJECT\n");
  writeFileSync(
    join(work, ".agent/commands/aside.md"),
    "---\ndescription: d\nside: true\n---\nSIDE $ARGUMENTS\n",
  );
  const config = (name) => {
    mkdirSync(join(root, name));
    writeFileSync(
      join(root, name, "config.json"),
      JSON.stringify({
        providers: {
          stand: { url: `http://127.0.0.1:${server.address().port}/v1` },
          far: { url: "https://api.example.com/v1", key_env: "FAR_KEY" },
        },
      }),
    );
    return {
      PATH: process.env.PATH,
      HOME: homedir(),
      AGENT_KEYCHAIN: process.env.AGENT_KEYCHAIN,
      AGENT_CONFIG: join(root, name),
      AGENT_STATE: join(root, "state"),
    };
  };
  const env = config("config");
  const run = (args, more = {}, input = "") =>
    new Promise((done) => {
      const child = execFile(
        BIN,
        args,
        { env: { ...env, ...more }, cwd: work, timeout: 60_000 },
        (e, out, err) => done({ code: e?.code ?? 0, out, err }),
      );
      child.stdin.end(input);
    });
  return { got, root, work, run, config };
}

test("token prints the key in use, and its list only the ends", async (t) => {
  const l = await lab(t);
  const r = await l.run(["token", "far"], { FAR_KEY: "made-up-1234" });
  assert.equal(r.out, "made-up-1234\n", r.err);
  const list = await l.run(["token", "far", "--list"], { FAR_KEY: "made-up-1234" });
  assert.equal(list.out, "1  default  …1234\n");
  assert.equal((await l.run(["token", "far"])).code, 2);
});

test("render-system shows what is sent, less what is left out, and the tools", async (t) => {
  const l = await lab(t);
  const all = await l.run(["render-system"]);
  assert.match(all.out, /You are a coding agent[^]*RULE-OF-THE-PROJECT/, all.err);
  const bare = await l.run(["render-system", "--no-project"]);
  assert.doesNotMatch(bare.out, /RULE-OF-THE-PROJECT/);
  const tool = await l.run(["render-system", "--tool", "bash"]);
  assert.match(tool.out, /^## bash\n\n/);
  assert.doesNotMatch(tool.out, /## read/);
});

test("auth export and import carry the stored keys", async (t) => {
  const l = await lab(t);
  const other = l.config("other");
  const carried = JSON.stringify({
    version: 1,
    credentials: [{ host: "api.example.com", account: "", key: "made-up-carried" }],
  });
  const taken = await l.run(["auth", "import", "-"], {}, carried);
  assert.equal(taken.out, "imported 1\n", taken.err);
  const none = await l.run(["auth", "export"]);
  assert.equal(none.code, 2);
  assert.equal(none.out, "");
  const file = join(l.root, "keys.json");
  writeFileSync(file, "old", { mode: 0o644 });
  const made = await l.run(["auth", "export", file]);
  assert.equal(made.out, "", made.err);
  assert.match(made.err, /holds 1 keys as they are/);
  assert.equal(statSync(file).mode & 0o777, 0o600);
  assert.deepEqual(
    JSON.parse(readFileSync(file, "utf8")).credentials,
    JSON.parse(carried).credentials,
  );
  const given = await l.run(["auth", "export", "-"]);
  assert.deepEqual(JSON.parse(given.out).credentials, JSON.parse(carried).credentials);
  await l.run(["auth", "import", join(l.root, "keys.json")], other);
  assert.equal((await l.run(["token", "far"], other)).out, "made-up-carried\n");
  const bad = await l.run(["auth", "import", "-"], {}, "not keys made-up-word");
  assert.equal(bad.code, 2);
  assert.doesNotMatch(bad.err, /made-up-word/);
});

test("/name, /reload, /sitrep, /ultrafast and a command that asks beside", async (t) => {
  const l = await lab(t);
  const r = await l.run(
    ["chat", "--model", "stand/m"],
    {},
    "first\n/name my work\n/name\n/reload\n/sitrep the tests\n/aside now\n/ultrafast\nsecond\n",
  );
  assert.match(r.out, /my work/, r.err);
  const bodies = l.got.map((b) => JSON.stringify(b.messages));
  assert.match(bodies[1], /Situation report\. Focus on the tests/);
  assert.match(bodies[2], /SIDE now/);
  // Neither side question stays in the talk.
  assert.doesNotMatch(bodies[3], /Situation report|SIDE now/);
  assert.equal(l.got[3].service_tier, "ultrafast");
});
