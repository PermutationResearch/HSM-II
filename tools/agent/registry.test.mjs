// `agent skill` against a registry of one's own: a folder, a Git repository and
// a web address that serves the same files.
import assert from "node:assert/strict";
import { execFile, execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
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

test("Skillshare reads search and info from the configured API without a client", async (t) => {
  const w = world(t);
  const hit = {
    scope: "alice",
    name: "pdf-tools",
    version: "2.0.1",
    publisher: { username: "rob" },
    weeklyDownloads: 14,
    keywords: ["pdf", "docs"],
    description: "Read documents",
  };
  const seen = [];
  const server = createServer((req, res) => {
    const url = new URL(req.url, "http://localhost");
    seen.push([
      url.pathname,
      url.searchParams.get("q"),
      url.searchParams.get("sort"),
      req.headers.authorization,
    ]);
    res.setHeader("Content-Type", "application/json");
    if (url.pathname === "/mirror/api/v1/search")
      return res.end(JSON.stringify({ total: 1, page: 1, perPage: 20, hits: [hit] }));
    if (url.pathname === "/mirror/api/v1/skills/@alice/pdf-tools")
      return res.end(
        JSON.stringify({
          ...hit,
          distTags: { latest: "2.0.1", old: "1.3.0" },
          versions: {
            "1.3.0": { deprecated: "Use version 2" },
            "1.4.0": { yanked: true },
            "2.0.1": { license: "BSD" },
          },
          owners: [{ username: "alice" }],
          downloads: { weekly: 14, total: 50 },
        }),
      );
    if (url.pathname === "/mirror/api/v1/skills/@alice/pdf-tools/versions/1.3.0")
      return res.end(JSON.stringify({ version: "1.3.0", deprecated: "Use version 2" }));
    res.writeHead(404).end();
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());
  mkdirSync(w.env.AGENT_CONFIG, { recursive: true });
  writeFileSync(
    join(w.env.AGENT_CONFIG, "config.json"),
    JSON.stringify({
      skills: { registryUrl: "http://127.0.0.1:" + server.address().port + "/mirror/" },
    }),
  );
  w.env.OMP_BIN = join(w.root, "unavailable");
  const results = JSON.parse(
    await w.agent("search", "read & write", "--sort", "downloads", "--json"),
  );
  assert.deepEqual(results.hits, [hit]);
  assert.match(
    await w.agent("search", "read", "docs"),
    /@alice\/pdf-tools 2\.0\.1\n  Read documents\n  14 weekly downloads · by rob · pdf, docs/,
  );
  const info = await w.agent("info", "@alice/pdf-tools");
  assert.match(info, /@alice\/pdf-tools@2\.0\.1 · BSD\nRead documents/);
  assert.match(info, /owners: alice\ndownloads: 14 weekly, 50 total/);
  for (const wanted of ["old", "^1.0.0", "1.3.0"]) {
    assert.deepEqual(JSON.parse(await w.agent("info", "@alice/pdf-tools@" + wanted, "--json")), {
      version: "1.3.0",
      deprecated: "Use version 2",
    });
  }
  await assert.rejects(
    w.agent("search", "read", "--sort", "random"),
    /relevance, downloads or recent/,
  );
  await assert.rejects(w.agent("info", "@alice/../no"), /expects @scope/);
  assert.deepEqual(seen, [
    ["/mirror/api/v1/search", "read & write", "downloads", undefined],
    ["/mirror/api/v1/search", "read docs", "relevance", undefined],
    ["/mirror/api/v1/skills/@alice/pdf-tools", null, null, undefined],
    ...[1, 2, 3].flatMap(() => [
      ["/mirror/api/v1/skills/@alice/pdf-tools", null, null, undefined],
      ["/mirror/api/v1/skills/@alice/pdf-tools/versions/1.3.0", null, null, undefined],
    ]),
  ]);
});

test("Skillshare installs verified tarballs, holds to the lock and refuses unsafe archives", async (t) => {
  const w = world(t);
  const archive = (extra = "") =>
    execFileSync("python3", [
      "-I",
      "-c",
      `
import io,sys,tarfile
with tarfile.open(mode="w:gz",fileobj=sys.stdout.buffer,format=tarfile.USTAR_FORMAT) as archive:
    for name,content in [("SKILL.md", b"---\\nname: pdf-tools\\ndescription: Local package\\n---\\nFixture\\n"), (sys.argv[1],b"fixture")]:
        if not name:continue
        item=tarfile.TarInfo(name)
        item.size=len(content)
        archive.addfile(item,io.BytesIO(content))
`,
      extra,
    ]);
  const integrity = (bytes) => "sha512-" + createHash("sha512").update(bytes).digest("base64");
  const packageName = "@alice/pdf-tools";
  const good = archive();
  let bytes = good;
  let expected = integrity(good);
  let latest = "1.0.0";
  const route = "/api/v1/skills/" + packageName;
  const notes = [];
  const server = createServer((req, res) => {
    notes.push([req.method, req.url, req.headers.authorization]);
    if (req.url === route)
      return res.end(
        JSON.stringify({
          distTags: { latest },
          versions: {
            "1.0.0": { integrity: expected },
            ...(latest === "1.1.0" ? { "1.1.0": { integrity: expected } } : {}),
          },
        }),
      );
    if (req.url === route + "/versions/" + latest + "/tarball") return res.end(bytes);
    res.writeHead(404).end();
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());
  mkdirSync(w.env.AGENT_CONFIG, { recursive: true });
  const configure = (flags = {}) =>
    writeFileSync(
      join(w.env.AGENT_CONFIG, "config.json"),
      JSON.stringify({
        skills: { registryUrl: "http://127.0.0.1:" + server.address().port, ...flags },
      }),
    );
  configure();
  const install = () => w.agent("install", packageName);
  const lock = () => JSON.parse(w.read(".omp", "skills.lock.json"));
  const selected = async () =>
    JSON.parse(await w.agent("list", "--json"))
      .filter((s) => s.name === "pdf-tools")
      .map((s) => s.own);
  bytes = Buffer.from("bad archive");
  await assert.rejects(install(), /integrity mismatch/);
  bytes = archive("../outside");
  expected = integrity(bytes);
  await assert.rejects(install(), /unsafe Skillshare/);
  assert.ok(!existsSync(join(w.project, ".omp", "skills.lock.json")));
  bytes = good;
  expected = integrity(good);
  await install();
  assert.deepEqual(lock(), {
    version: 1,
    skills: {
      [packageName]: {
        version: "1.0.0",
        integrity: expected,
        resolved: route + "/versions/1.0.0/tarball",
      },
    },
  });
  assert.deepEqual(JSON.parse(w.read(".omp", "skills.json")), {
    skills: { [packageName]: "^1.0.0" },
  });
  assert.deepEqual(await selected(), [false]);
  configure({ enablePiProject: false });
  assert.deepEqual(await selected(), []);
  await w.agent("install", packageName, "--global");
  assert.deepEqual(await selected(), [true]);
  configure({ enablePiProject: false, enablePiUser: false });
  assert.deepEqual(await selected(), []);
  configure({ enablePiUser: false });
  assert.deepEqual(await selected(), [false]);
  configure();
  assert.deepEqual(await selected(), [false]);
  await w.agent("uninstall", packageName, "--global");
  assert.deepEqual(await selected(), [false]);
  bytes = archive("scripts/test.py");
  expected = integrity(bytes);
  await assert.rejects(w.agent("install"), /integrity differs from the lock/);
  latest = "1.1.0";
  await assert.rejects(w.agent("update"), /ships scripts/);
  assert.equal(lock().skills[packageName].version, "1.0.0");
  await w.agent("update", "--yes");
  assert.equal(lock().skills[packageName].version, "1.1.0");
  await w.agent("uninstall", packageName);
  assert.deepEqual(await selected(), []);
  assert.ok(notes.every(([method, , auth]) => method === "GET" && auth === undefined));
});

test("Skillshare publishes a deterministic release without sending official credentials to a mirror", async (t) => {
  const w = world(t);
  const at = w.skill("example", "1.2.3", { ".env": "private", "readme.txt": "docs" });
  const manifest = join(at, "SKILL.md");
  writeFileSync(
    manifest,
    readFileSync(manifest, "utf8").replace("version: 1.2.3", 'metadata:\n  version: "1.2.3"'),
  );
  const received = [];
  const server = createServer(async (req, res) => {
    const parts = [];
    for await (const block of req) parts.push(block);
    received.push({
      headers: req.headers,
      method: req.method,
      path: req.url,
      body: Buffer.concat(parts),
    });
    if (received.length === 2) res.writeHead(307, { Location: "/elsewhere" });
    res.end(
      JSON.stringify({ scope: "sample", name: "example", version: "1.2.3", tags: ["preview"] }),
    );
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());
  mkdirSync(w.env.AGENT_CONFIG, { recursive: true });
  writeFileSync(
    join(w.env.AGENT_CONFIG, "config.json"),
    JSON.stringify({
      skills: { registryUrl: "http://127.0.0.1:" + server.address().port },
    }),
  );
  w.env.OMP_BIN = join(w.root, "missing-client");
  w.env.SKILLS_TOKEN = "official-fixture";
  delete w.env.AGENT_SKILLS_MIRROR_TOKEN;
  const publish = (...args) =>
    w.agent("publish", at, "--scope", "sample", "--tag", "preview", ...args);
  const preview = await publish("--dry-run");
  await assert.rejects(publish(), /AGENT_SKILLS_MIRROR_TOKEN/);
  assert.equal(received.length, 0);
  w.env.AGENT_SKILLS_MIRROR_TOKEN = "scoped-fixture";
  assert.match(await publish(), /published @sample\/example@1\.2\.3/);
  const { headers, method, path, body } = received[0];
  assert.equal(method, "PUT");
  assert.equal(path, "/api/v1/skills/@sample/example/versions/1.2.3");
  assert.equal(headers.authorization, "Bearer scoped-fixture");
  assert.equal(headers["content-type"], "application/gzip");
  assert.equal(headers["x-skill-tag"], "preview");
  const integrity = "sha512-" + createHash("sha512").update(body).digest("base64");
  assert.equal(headers["x-skill-integrity"], integrity);
  assert.ok(preview.includes(integrity));
  const files = execFileSync("tar", ["tzf", "-"], { input: body, encoding: "utf8" });
  assert.deepEqual(files.trim().split("\n").sort(), ["SKILL.md", "readme.txt"]);
  await assert.rejects(publish(), /redirected/);
  writeFileSync(join(at, "readme.txt"), w.env.SKILLS_TOKEN);
  await assert.rejects(publish(), /looks like a key/);
  assert.equal(received.length, 2);
});
