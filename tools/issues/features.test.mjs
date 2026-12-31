// Pictures, the proxy, toolchains, artifact caches, and the cache folders.
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { createHash, createHmac, randomBytes } from "node:crypto";
import { once } from "node:events";
import {
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { delimiter, join } from "node:path";
import test from "node:test";
import {
  BIN,
  OWNER,
  REAL_AGENT,
  commented,
  issue,
  lab,
  model,
  serve,
  sorted,
  until,
} from "./lab.mjs";

const PNG = Buffer.from("89504e470d0a1a0a0000000d4948445200000001000000010806000000", "hex");
const api = (l) => l.gh().filter(({ a }) => a[0] === "api" && a.includes("POST"));
const gitData = (l) => api(l).filter(({ a }) => a[1].includes("/git/"));
const commit = (l, files, message = "more") => {
  for (const [name, content] of Object.entries(files)) {
    mkdirSync(join(l.src, name, ".."), { recursive: true });
    writeFileSync(join(l.src, name), content);
    l.git("add", "-f", name);
  }
  l.git("commit", "-qm", message);
  l.git("push", "-q", "origin", "main");
};

test("pictures of a comment are shown, and go to a branch of their own only after yes", (t) => {
  const l = lab(t);
  commit(l, { "docs/shot 1.png": PNG, "notes.txt": "x" });
  l.world({ issues: { 3: issue(3, "How?", "tell me") } });
  l.answers(
    sorted("question", {
      answer:
        'Look: ![a](docs/shot%201.png) <img src="docs/shot%201.png"> ![b](https://x.org/y.png)',
    }),
  );
  l.ok("do", "o/r#3");
  l.ok("run");
  const [d] = l.drafts();
  const link =
    /https:\/\/github\.com\/o\/r\/blob\/issues-images\/[0-9a-f]{16}\/[0-9a-f]{8}-shot_1\.png\?raw=true/;
  assert.match(
    d.body,
    new RegExp(`^Look: !\\[a\\]\\(${link.source}\\) <img src="${link.source}">`),
  );
  assert.ok(d.body.endsWith("![b](https://x.org/y.png)"), "addresses elsewhere stay");

  const no = l.post(d.id, "no");
  assert.match(no.stdout, /become public with the text[^]*8?shot_1\.png {2}\(29 bytes\)/);
  assert.deepEqual(gitData(l), [], "nothing is uploaded before the yes");
  const yes = l.post(d.id, "yes");
  assert.equal(yes.status, 0, yes.stdout);
  const calls = l.sent().map(({ a }) => (a[0] === "api" ? a[1].split("/git/")[1] : a[1]));
  assert.deepEqual(calls.slice(0, 5), ["blobs", "trees", "commits", "refs", "comment"]);
  const [blob, tree, made, ref] = gitData(l).map(({ text }) => JSON.parse(text));
  assert.deepEqual(Buffer.from(blob.content, "base64"), PNG);
  assert.equal(tree.tree.length, 1, "the same file goes once");
  assert.deepEqual(made.parents, []);
  assert.match(ref.ref, /^refs\/heads\/issues-images\//);
});

test("a picture that may not go holds back the whole comment", (t) => {
  const l = lab(t, { max_image_bytes: 28 });
  commit(l, { "big.png": PNG, "lie.png": "not a picture" });
  writeFileSync(join(l.root, "out.png"), PNG);
  symlinkSync(join(l.root, "out.png"), join(l.src, "link.png"));
  l.git("add", "link.png");
  l.git("commit", "-qm", "link");
  l.git("push", "-q", "origin", "main");
  const bad = [
    ["big.png", /over the 28-byte image limit/],
    ["lie.png", /content does not match its \.png extension/],
    ["link.png", /resolves outside the checkout/],
    ["../../etc/x.png", /cannot be read from the checkout|resolves outside/],
    ["add.sh", /is not an image/],
  ];
  for (const [n, [path, why]] of bad.entries()) {
    l.world({ issues: { [n + 1]: issue(n + 1, "How?", "tell me") } });
    l.answers(sorted("question", { answer: `![a](${path})` }));
    l.ok("do", `o/r#${n + 1}`);
    l.ok("run");
    const d = l.drafts().find((x) => x.number === n + 1);
    const r = l.post(d.id, "yes");
    assert.equal(r.status, 2, path);
    assert.match(r.stdout, why, path);
    assert.match(r.stdout, /nothing was posted/);
  }
  assert.deepEqual(l.sent(), []);
});

test("pictures of a change go up after code-agent's yes, and before it posts", (t) => {
  const l = lab(t);
  const work = join(l.root, "worked");
  mkdirSync(work);
  writeFileSync(join(work, "after.png"), PNG);
  writeFileSync(
    join(l.fake, "offer.json"),
    JSON.stringify({ root: work, body: "Now: ![after](after.png)" }),
  );
  l.world({ issues: { 7: issue(7, "add.sh subtracts", "x") } });
  l.answers(sorted("bug"), "ok");
  l.ok("do", "o/r#7");
  l.ok("run");
  const [d] = l.drafts();
  const offer = () =>
    JSON.parse(readFileSync(join(l.env.AGENT_STATE, d.run, "draft.json"), "utf8"));
  assert.match(
    offer().body,
    /^Now: !\[after\]\(https:\/\/github\.com\/o\/r\/blob\/issues-images\//,
  );
  assert.match(l.post(d.id, "yes,no").stdout, /become public/);
  assert.deepEqual(gitData(l), [], "the yes for the labels uploads nothing");
  const r = l.post(d.id, "yes");
  assert.equal(r.status, 0, r.stdout);
  assert.deepEqual(
    gitData(l).map(({ a }) => a[1].split("/git/")[1]),
    ["blobs", "trees", "commits", "refs"],
  );
});

/** `mise` and `rustup` that only keep a note of what they were asked. */
function managers(l) {
  const script = (name, text) =>
    writeFileSync(join(l.bin, name), `#!/bin/sh\n${text}`, { mode: 0o755 });
  const tools = join(l.root, "tools");
  script(
    "mise",
    `echo "$*" >>${l.fake}/mise.log
spec=$2; at=${tools}/$spec
case $1 in
  where) [ -d $at ] && echo $at || exit 1;;
  install) mkdir -p $at/bin; printf '#!/bin/sh\\necho %s\\n' $spec >$at/bin/node; chmod +x $at/bin/node;;
  bin-paths) echo $at/bin;;
esac
`,
  );
  script("rustup", `echo "$*" >>${l.fake}/rustup.log\n`);
  return {
    tools,
    log: (n) => (existsSync(join(l.fake, n)) ? readFileSync(join(l.fake, n), "utf8") : ""),
  };
}

test("the project's tools are used, and downloaded only when the settings say so", (t) => {
  const l = lab(t, {
    toolchains: { tools: { uv: "0.5.1" }, append_shims: { nodelike: "node" } },
  });
  const m = managers(l);
  commit(l, {
    ".nvmrc": "v20.1.0\n",
    "rust-toolchain.toml": '[toolchain]\nchannel = "1.84.0"\ncomponents = ["clippy"]\n',
  });
  l.world({ issues: { 1: issue(1, "a", "x"), 2: issue(2, "b", "x") } });
  l.answers(sorted("bug"), "ok");
  l.ok("do", "o/r#1");
  l.ok("run");
  assert.doesNotMatch(m.log("mise.log"), /install/, "nothing is downloaded by default");
  assert.equal(m.log("rustup.log"), "");
  assert.match(
    l.ok("log", l.events()[0].id),
    /node@20\.1\.0 is not installed and `downloads` is off/,
  );
  assert.equal(l.envs().at(-1).env.RUSTUP_AUTO_INSTALL, undefined);
  assert.match(l.envs().at(-1).env.AGENT_SHOP_ENV, /"RUSTUP_AUTO_INSTALL":"0"/);

  l.config((c) => (c.downloads = true));
  l.answers(sorted("bug"), "ok");
  l.ok("do", "o/r#2");
  l.ok("run");
  assert.match(m.log("mise.log"), /^install node@20\.1\.0$/m);
  assert.match(m.log("mise.log"), /^install uv@0\.5\.1$/m);
  assert.match(
    m.log("rustup.log"),
    /^toolchain install 1\.84\.0 --profile minimal --component clippy$/m,
  );
  const call = l.envs().findLast((x) => x.a[0] === "issue");
  const path = call.env.PATH.split(delimiter);
  assert.equal(path[0], join(m.tools, "node@20.1.0/bin"));
  const shim = path.at(-1);
  assert.equal(
    spawnSync(join(shim, "nodelike"), { encoding: "utf8" }).stdout.trim(),
    "node@20.1.0",
  );
  assert.ok(!process.env.PATH.includes(m.tools), "only the run's PATH");
});

/** The files an entry of the cache holds, per key. */
const entries = (l, name) => {
  const at = join(l.root, "home/artifact-cache", name, "o__r");
  return existsSync(at) ? readdirSync(at).filter((x) => !x.startsWith(".")) : [];
};

test("`issues warm` builds what is missing, keys it by the sources and drops the old", (t) => {
  const lib = {
    name: "lib",
    key_paths: ["native"],
    output_dir: "native/out",
    required_globs: ["*.bin"],
    max_entries_per_repo: 2,
    build_command: "mkdir -p native/out && cp native/src.txt native/out/a.bin && echo built",
  };
  const l = lab(t, { artifact_caches: [lib] });
  l.env.AGENT_BIN = REAL_AGENT;
  commit(l, { ".gitignore": "native/out/\n", "native/src.txt": "one\n" });
  assert.match(l.ok("warm"), /o\/r lib: ready/);
  const [first] = entries(l, "lib");
  const held = (k) =>
    readFileSync(join(l.root, "home/artifact-cache/lib/o__r", k, "a.bin"), "utf8");
  assert.equal(held(first), "one\n");
  const manifest = JSON.parse(
    readFileSync(join(l.root, "home/artifact-cache/lib/o__r", first, "manifest.json"), "utf8"),
  );
  assert.deepEqual([manifest.cache, manifest.key, manifest.files], ["lib", first, ["a.bin"]]);
  const again = l.run("warm", "o/r");
  assert.doesNotMatch(again.stderr, /building/, "the same sources are not built twice");
  for (const word of ["two", "three"]) {
    commit(l, { "native/src.txt": `${word}\n` });
    l.ok("warm");
  }
  assert.deepEqual(entries(l, "lib").map(held).sort(), ["three\n", "two\n"]);
  l.config((_c, r) => (r.artifact_caches[0].build_command = "exit 3"));
  const bad = l.run("warm");
  assert.equal(bad.status, 1);
  assert.match(bad.stdout, /lib: the build ended with 3/);
});

test("a run gets saved output, shared and private folders, and what it leaves is cleared", async (t) => {
  const l = lab(t);
  l.env.AGENT_BIN = REAL_AGENT;
  const shared = join(l.root, "shared");
  commit(l, {
    ".gitignore": "native/out/\nnode_modules/\n",
    "native/src.txt": "one\n",
    "shot.png": PNG,
  });
  // A stale file of the source folder, which `with` brings and the cache replaces.
  mkdirSync(join(l.src, "native/out"), { recursive: true });
  writeFileSync(join(l.src, "native/out/a.bin"), "stale\n");
  l.config((_c, r) =>
    Object.assign(r, {
      engine: "local",
      model: "m",
      with: ["native/out"],
      prepare:
        "mkdir -p node_modules && echo x >node_modules/dep && test $(cat native/out/a.bin) = one || { echo now: $(cat native/out/a.bin); ls -laR native; exit 1; }",
      check: `test -f node_modules/dep && echo s >>"$S_CACHE/seen" && mkdir -p "$P_CACHE" && echo p >"$P_CACHE/x" && echo "$P_CACHE $GREETING" >>"$S_CACHE/private" && sh add.sh 1 1`,
      shared_caches: [{ name: "s", path: shared, env: "S_CACHE" }],
      private_caches: [{ name: "p", relpath: "p", env: "P_CACHE" }],
      env: { GREETING: "hello" },
      reclaim_dirs: ["node_modules"],
      artifact_caches: [
        {
          name: "lib",
          key_paths: ["native"],
          output_dir: "native/out",
          required_files: ["a.bin"],
          build_command: "mkdir -p native/out && cp native/src.txt native/out/a.bin",
          build_on_miss: true,
        },
      ],
    }),
  );
  l.world({ issues: { 7: issue(7, "add.sh subtracts", "add.sh 2 3 gives -1") } });
  const steps = [
    JSON.stringify(sorted("bug", { branch: "add it" })),
    ["write", { path: "add.test.sh", content: 'test "$(sh add.sh 2 3 | tail -1)" = 5\n' }],
    JSON.stringify({ reproduced: true, command: "sh add.test.sh" }),
    ["write", { path: "add.sh", content: "echo $(($1 + $2))\n" }],
    // The sources of the library change, so its output is saved under a new key.
    ["write", { path: "native/src.txt", content: "two\n" }],
    ["bash", { command: "cp native/src.txt native/out/a.bin" }],
    "## Cause\n\nIt subtracted.\n\n![before](shot.png)",
    // What an owner says next.
    JSON.stringify({ do: "change", answer: "" }),
    ["write", { path: "more.txt", content: "more\n" }],
    "Added it.\n\n![before](shot.png)",
  ];
  const { url } = await model(t, steps);
  l.config((_c, r) => (r.url = url));
  l.env.AGENT_API_KEY = "k";
  const s = await serve(t, l);
  l.ok("do", "o/r#7");
  await until(
    "the end",
    () => l.events()[0].state !== "waiting" && l.events()[0].state !== "running",
  );
  assert.equal(l.events()[0].state, "done", l.ok("log", l.events()[0].id));
  const [d] = l.drafts();
  const run = join(l.env.AGENT_STATE, d.run);
  const root = JSON.parse(readFileSync(join(run, "draft.json"), "utf8")).root;
  assert.ok(existsSync(join(shared, "seen")), "the shared folder was written");
  const [private_, greeting] = readFileSync(join(shared, "private"), "utf8")
    .split("\n")[0]
    .split(" ");
  assert.equal(private_, join(run, "tmp/cache/p"));
  assert.equal(greeting, "hello");
  // Reclaiming comes just after the event is marked done.
  await until("the scratch folder to go", () => !existsSync(join(run, "tmp")));
  await until("the packages to go", () => !existsSync(join(root, "node_modules")));
  assert.ok(existsSync(join(root, "add.sh")), "the work stays");
  assert.deepEqual(
    entries(l, "lib")
      .map((k) => readFileSync(join(l.root, "home/artifact-cache/lib/o__r", k, "a.bin"), "utf8"))
      .sort(),
    ["one\n", "two\n"],
  );
  assert.match(l.ok("log", l.events()[0].id), /restored/);

  // It is gone on with: what was deleted is prepared again.
  const [mended] = [d.id];
  l.config((_c, r) => (r.prepare = "mkdir -p node_modules && echo x >node_modules/dep"));
  await s.hook("issue_comment", commented(4, 7, "/agent also add more.txt", OWNER));
  await until("the change", () => l.events().every((e) => e.state === "done"));
  assert.ok(existsSync(join(root, "more.txt")), l.ok("log", l.events()[1].id));
  await until("the packages to go again", () => !existsSync(join(root, "node_modules")));

  const newest = l.drafts().find((x) => x.id !== mended) ?? d;
  const r = l.post(newest.id, "yes,yes");
  assert.equal(r.status, 0, r.stdout);
  const order = l
    .sent()
    .map(({ a }) => (a[0] === "api" ? a[1].split("/git/")[1] : a.slice(0, 2).join(" ")));
  assert.ok(order.indexOf("refs") < order.indexOf("pr create"), order.join());
  assert.ok(order.indexOf("refs") >= 0, order.join());
  assert.match(l.gh().find(({ a }) => a[1] === "create").text, /issues-images\/[0-9a-f]{16}/);
});

test("with a proxy, only it holds the login, and it does only what is on its list", async (t) => {
  const l = lab(t);
  l.env.AGENT_BIN = REAL_AGENT;
  const key = randomBytes(16).toString("hex");
  const home = join(l.root, "proxy-home");
  mkdirSync(home);
  writeFileSync(
    join(home, "config.json"),
    JSON.stringify({ repos: [{ name: "o/r", dir: l.src }] }),
  );
  const proxy = spawn(BIN, ["proxy", "--port", "0"], {
    env: { ...l.env, ISSUES_HOME: home, ISSUES_PROXY_KEY: key, ISSUES_PROXY_FORGE: l.root },
    stdio: ["ignore", "pipe", "pipe"],
  });
  t.after(() => proxy.kill());
  let log = "";
  proxy.stderr.on("data", (x) => (log += x));
  const [first] = await once(proxy.stdout, "data");
  const at = /http:\/\/[\d.:]+/.exec(String(first))[0];
  // This side has a `gh` without a login, and no way to the remote.
  const bare = join(l.root, "no-login");
  mkdirSync(bare);
  writeFileSync(join(bare, "gh"), "#!/bin/sh\necho 'gh: not logged in' >&2\nexit 4\n", {
    mode: 0o755,
  });
  writeFileSync(join(bare, "code-agent"), `#!/bin/sh\nexec ${REAL_AGENT} "$@"\n`, { mode: 0o755 });
  const proxyPath = l.env.PATH;
  l.env.PATH = `${bare}${delimiter}${process.env.PATH}`;
  l.env.ISSUES_PROXY_URL = at;
  l.env.ISSUES_PROXY_KEY = key;
  assert.ok(proxyPath !== l.env.PATH);
  l.config((_c, r) => Object.assign(r, { engine: "local", model: "m", check: "sh add.sh 1 1" }));
  l.world({ issues: { 7: issue(7, "add.sh subtracts", "add.sh 2 3 gives -1") } });
  const { url } = await model(t, [
    JSON.stringify(sorted("bug", { branch: "add it" })),
    ["write", { path: "add.test.sh", content: 'test "$(sh add.sh 2 3 | tail -1)" = 5\n' }],
    JSON.stringify({ reproduced: true, command: "sh add.test.sh" }),
    ["write", { path: "add.sh", content: "echo $(($1 + $2))\n" }],
    "It subtracted; now it adds.",
  ]);
  l.config((_c, r) => (r.url = url));
  l.env.AGENT_API_KEY = "k";
  l.ok("do", "o/r#7");
  const child = spawn(BIN, ["run"], { env: l.env, stdio: "ignore" });
  await once(child, "exit");
  assert.equal(l.events()[0].state, "done", l.ok("log", l.events()[0].id) + log);
  const [d] = l.drafts();
  const r = l.post(d.id, "yes,yes");
  assert.equal(r.status, 0, r.stdout + log);
  const there = execFileSync("git", ["-C", l.remote, "show", "agent/issue-7-add-it:add.sh"], {
    encoding: "utf8",
  });
  assert.equal(there, "echo $(($1 + $2))\n");
  await until("the proxy's words", () => /proxy: gh o\/r pr create/.test(log));
  assert.match(log, /proxy: push o\/r .*refs\/heads\/agent\/issue-7-add-it.* -> 0/);
  assert.match(log, /proxy: gh o\/r pr create .* -> 0/);
  assert.match(log, /proxy: fetch o\/r main -> 0/);

  const forward = (program, args, env = l.env) =>
    spawnSync(BIN, ["forward", `/usr/bin/${program}`, program, ...args], {
      cwd: l.src,
      env,
      encoding: "utf8",
    });
  const refused = [
    ["gh", ["repo", "delete", "o/r", "--yes"]],
    ["gh", ["issue", "comment", "7", "--repo", "other/repo", "--body", "x"]],
    ["gh", ["issue", "view", "https://github.com/other/repo/issues/1"]],
    ["gh", ["api", "repos/o/r/keys", "--method", "POST", "-f", "key=x"]],
    ["gh", ["api", "repos/o/r", "--method", "DELETE"]],
    ["gh", ["auth", "token"]],
    ["git", ["push", "origin", "HEAD:refs/heads/main"]],
    [
      "git",
      [
        "push",
        "origin",
        "refs/heads/main:refs/heads/agent/x",
        "--force-with-lease=refs/heads/agent/x:abc",
      ],
    ],
    ["git", ["push", "origin", "HEAD:refs/tags/v1"]],
  ];
  const before = l.gh().length;
  for (const [program, args] of refused) {
    const x = forward(program, args);
    assert.notEqual(x.status, 0, args.join(" "));
    assert.match(x.stderr, /refused|not in the settings/, args.join(" "));
  }
  assert.equal(l.gh().length, before, "none of them reached gh");
  // What posting a refusal and moving a tag need.
  const no = forward("gh", [
    "api",
    "repos/o/r/issues/7/reactions",
    "--method",
    "POST",
    "-f",
    "content=-1",
  ]);
  assert.equal(no.status, 0, no.stderr);
  const commit = l.git("rev-parse", "origin/main");
  const got = forward("git", ["fetch", "-q", "origin", commit]);
  assert.equal(got.status, 0, got.stderr);
  assert.equal(l.git("rev-parse", "FETCH_HEAD"), commit);
  const wrong = forward("gh", ["issue", "view", "7", "--repo", "o/r"], {
    ...l.env,
    ISSUES_PROXY_KEY: "x".repeat(32),
  });
  assert.match(wrong.stderr, /signature is not right/);
  const old = JSON.stringify({ op: "gh", repo: "o/r", args: ["issue", "view", "7"] });
  const then = String(Math.floor(Date.now() / 1000) - 120);
  const hash = createHash("sha256").update(old).digest("hex");
  const stale = await fetch(`${at}/call`, {
    method: "POST",
    body: old,
    headers: {
      "x-issues-timestamp": then,
      "x-issues-signature": createHmac("sha256", key)
        .update(`POST\n/call\n${then}\n${hash}`)
        .digest("hex"),
    },
  });
  assert.equal(stale.status, 401, "an old call cannot be said again");
  assert.equal(await (await fetch(`${at}/healthz`)).text(), "ok");
});
