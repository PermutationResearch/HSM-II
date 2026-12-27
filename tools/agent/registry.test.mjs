// `agent skill` against a registry of one's own: a folder, a Git repository and
// a web address that serves the same files.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { once } from "node:events";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { promisify } from "node:util";

const BIN = process.env.AGENT_BIN ?? join(import.meta.dirname, "agent");
const run = promisify(execFile);

function world(t) {
  const root = mkdtempSync(join(tmpdir(), "registry-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const project = join(root, "project");
  mkdirSync(project);
  const env = {
    ...process.env,
    AGENT_CONFIG: join(root, "config"),
    AGENT_STATE: join(root, "state"),
    GIT_AUTHOR_NAME: "t",
    GIT_AUTHOR_EMAIL: "t@example.test",
    GIT_COMMITTER_NAME: "t",
    GIT_COMMITTER_EMAIL: "t@example.test",
  };
  const agent = async (...words) =>
    (await run(BIN, ["skill", ...words], { env, cwd: project })).stdout;
  /** Writes a skill folder. */
  const skill = (name, version, more = {}) => {
    const at = join(root, "src", name);
    mkdirSync(at, { recursive: true });
    writeFileSync(
      join(at, "SKILL.md"),
      `---\nname: ${name}\nversion: ${version}\ndescription: Does ${name} things\n---\nBody.\n`,
    );
    for (const [file, text] of Object.entries(more)) writeFileSync(join(at, file), text);
    return at;
  };
  const read = (...path) => readFileSync(join(project, ...path), "utf8");
  return { root, project, env, agent, skill, read };
}

test("publish, search, info, install, update and uninstall with a folder registry", async (t) => {
  const w = world(t);
  const reg = join(w.root, "reg");
  mkdirSync(reg);
  const at = w.skill("tidy", "1.0.0");
  const r = ["--registry", reg];
  assert.match(await w.agent("publish", at, "--scope", "me", "--dry-run", ...r), /1 files/u);
  assert.equal(existsSync(join(reg, "index.json")), false);
  await w.agent("publish", at, "--scope", "me", ...r);
  await assert.rejects(w.agent("publish", at, "--scope", "me", ...r), /never changed/u);
  assert.match(await w.agent("search", "tidy", ...r), /me\/tidy/u);
  await assert.rejects(w.agent("search", "nothing", ...r));
  await w.agent("install", "me/tidy", ...r);
  assert.match(w.read(".agent/skills/tidy/SKILL.md"), /1\.0\.0/u);
  assert.match(w.read("skills.json"), /"me\/tidy":"\^1\.0\.0"/u);
  assert.match(w.read("skills.lock.json"), /"version":"1\.0\.0"/u);

  assert.equal(await w.agent("version", "minor", at), "1.1.0\n");
  await w.agent("publish", at, "--scope", "me", ...r);
  // Without a name, what the lock file says is installed again.
  rmSync(join(w.project, ".agent"), { recursive: true });
  await w.agent("install", ...r);
  assert.match(w.read(".agent/skills/tidy/SKILL.md"), /1\.0\.0/u);
  await w.agent("update", ...r);
  assert.match(w.read(".agent/skills/tidy/SKILL.md"), /1\.1\.0/u);

  await w.agent("yank", "me/tidy@1.1.0", ...r);
  await w.agent("deprecate", "me/tidy@1.0.0", "use", "another", ...r);
  const info = await w.agent("info", "me/tidy", ...r);
  assert.match(info, /1\.1\.0 {2}taken back/u);
  assert.match(info, /deprecated: use another/u);
  await w.agent("yank", "me/tidy@1.1.0", "--undo", ...r);
  await w.agent("tag", "me/tidy@1.0.0", "stable", ...r);
  assert.match(await w.agent("info", "me/tidy", "--json", ...r), /"stable":"1\.0\.0"/u);

  await w.agent("uninstall", "tidy");
  assert.equal(existsSync(join(w.project, ".agent/skills/tidy")), false);
  assert.equal(w.read("skills.json"), '{"skills":{}}\n');
});

test("registry precedence is the flag, native setting, then omp setting", async (t) => {
  const w = world(t);
  const folder = join(w.root, "registry");
  const empty = join(w.root, "empty");
  for (const path of [folder, empty, w.env.AGENT_CONFIG]) mkdirSync(path, { recursive: true });
  const config = (skills) =>
    writeFileSync(join(w.env.AGENT_CONFIG, "config.json"), JSON.stringify({ skills }));
  config({ registryUrl: folder });
  await w.agent("publish", w.skill("tidy", "1.0.0"), "--scope", "me");
  assert.match(await w.agent("search", "tidy"), /me\/tidy/u);
  config({ registry_url: empty, registryUrl: folder });
  await assert.rejects(w.agent("search", "tidy"), /no skill in the registry/u);
  assert.match(await w.agent("search", "tidy", "--registry", folder), /me\/tidy/u);
});

test("publish refuses a key, install asks about scripts and checks the sum", async (t) => {
  const w = world(t);
  const reg = join(w.root, "reg");
  mkdirSync(reg);
  const r = ["--registry", reg];
  const leaky = w.skill("leaky", "1.0.0", { "notes.txt": `ghp_${"a".repeat(36)}\n` });
  await assert.rejects(w.agent("publish", leaky, ...r), /looks like a key/u);
  const at = w.skill("runs", "0.1.0", { "go.sh": "#!/bin/sh\necho hi\n" });
  await w.agent("publish", at, "--scope", "me", ...r);
  await assert.rejects(w.agent("install", "me/runs", ...r), /ships scripts \(go\.sh\)/u);
  assert.equal(existsSync(join(w.project, ".agent/skills/runs")), false);
  writeFileSync(join(reg, "packages/me/runs/0.1.0/go.sh"), "#!/bin/sh\necho changed\n");
  await assert.rejects(w.agent("install", "me/runs", "-y", ...r), /sum differs/u);
  await assert.rejects(w.agent("owner", "me/runs", ...r), /skills\.omp\.sh/u);
});

test("a Git registry is pushed to, and a web address is read", async (t) => {
  const w = world(t);
  const bare = join(w.root, "reg.git");
  await run("git", ["init", "--quiet", "--bare", bare]);
  const at = w.skill("shared", "2.0.0");
  await w.agent("publish", at, "--scope", "us", "--registry", `file://${bare}`);
  const out = join(w.root, "out");
  await run("git", ["clone", "--quiet", bare, out]);
  const server = createServer((req, res) => {
    const file = join(out, decodeURIComponent(req.url));
    if (!existsSync(file)) return res.writeHead(404).end();
    res.end(readFileSync(file));
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());
  const web = ["--registry", `http://127.0.0.1:${server.address().port}`];
  await w.agent("install", "shared@^2.0.0", "-g", ...web);
  const got = readFileSync(join(w.env.AGENT_CONFIG, "skills/shared/SKILL.md"), "utf8");
  assert.match(got, /2\.0\.0/u);
  await assert.rejects(w.agent("yank", "us/shared@2.0.0", ...web), /only read/u);
});

test("explicit Skillshare operations preserve argv, prompts and the client's status", async (t) => {
  const w = world(t);
  w.env.OMP_BIN = join(w.root, "test omp");
  writeFileSync(w.env.OMP_BIN, '#!/bin/sh\nprintf "%s\\n" "$@"\nexit "${CODE:-0}"\n', {
    mode: 0o755,
  });
  const url = "https://skills.omp.sh";
  const runOmp = async (...args) => (await w.agent(...args, "--registry", url)).trim().split("\n");
  assert.deepEqual(await runOmp("search", "two words", "--json", "--sort", "downloads"), [
    "skill",
    "search",
    `--registry=${url}`,
    "--json",
    "--sort=downloads",
    "--",
    "two words",
  ]);
  assert.deepEqual(
    await runOmp(
      "token",
      "create",
      "ci",
      "--package",
      "@a/x",
      "--package",
      "@a/y",
      "--expires",
      "10",
    ),
    [
      "skill",
      "token",
      `--registry=${url}`,
      "--expires=10",
      "--package=@a/x",
      "--package=@a/y",
      "--",
      "create",
      "ci",
    ],
  );
  assert.deepEqual(await runOmp("install", "@a/x@^1.2", "-g", "-y"), [
    "skill",
    "install",
    `--registry=${url}`,
    "--global",
    "--yes",
    "--",
    "@a/x@^1.2",
  ]);
  w.env.CODE = "7";
  await assert.rejects(runOmp("publish", ".", "--dry-run"), { code: 7 });
});
