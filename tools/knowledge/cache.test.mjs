import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  mkdirSync,
  mkdtempSync,
  realpathSync,
  renameSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { projectCache } from "./cache.mjs";
import { readPage, serve } from "./server.mjs";

function fixture(t, count = 2) {
  const home = realpathSync.native(mkdtempSync(join(tmpdir(), "kb-live-")));
  t.after(() => rmSync(home, { recursive: true, force: true }));
  const root = join(home, "project");
  const docsRoot = join(home, "docs");
  mkdirSync(join(root, ".git"), { recursive: true });
  mkdirSync(join(docsRoot, "llm"), { recursive: true });
  const routes = Array.from({ length: count }, (_, n) => "/guide/doc" + n);
  const file = (n) => join(docsRoot, "llm", "doc" + n + ".md");
  const mapping = Object.fromEntries(routes.map((path, n) => [path, "/llm/doc" + n + ".md"]));
  writeFileSync(join(docsRoot, "route-to-llm.json"), JSON.stringify(mapping));
  routes.forEach((route, n) => writeFileSync(file(n), "# Title " + n + "\nFirst\n"));
  const events = [];
  const options = { root, docsRoot, routes, watchChanges: true, onCache: (e) => events.push(e) };
  return { home, root, routes, file, options, events };
}

const md = "text/markdown";
function mock(options) {
  return projectCache(options, async ({ pages }) => ({
    close: async () => {},
    read: async (route, type) =>
      Buffer.from(type === md ? pages.find((p) => p.route === route).markdown : "html"),
  }));
}

test("an edit invalidates only changed responses across shared readers and separates representations", async (t) => {
  const { file, options, routes, events } = fixture(t);
  const cache = mock(options);
  const [a, b] = routes;
  await cache.read(a, md);
  assert.equal((await cache.read(a, "text/html")).body.toString(), "html");
  const initial = await cache.read(b, md);
  assert.equal(await cache.read(b + ".md"), initial);
  writeFileSync(file(0) + ".next", "# Title 0\nFresh\n");
  renameSync(file(0) + ".next", file(0));
  assert.match((await cache.read(a, md)).body.toString(), /Fresh/);
  assert.equal(await cache.read(b, md), initial);
  assert.deepEqual(events.filter((e) => e.kind === "refresh").at(-1), {
    kind: "refresh",
    changed: [a],
    reused: 2,
  });
  assert.equal(events.at(-1).kind, "hit");
  assert.equal(await cache.read("/guide/other", md), undefined);
});

test("invalid and replaced sources fail closed, restoring a valid document recovers", async (t) => {
  const { root, options, routes, file } = fixture(t);
  const cache = mock(options);
  await cache.read(routes[0], md);
  renameSync(file(0), file(0) + ".original");
  symlinkSync(file(1), file(0));
  await assert.rejects(cache.read(routes[0], md));
  rmSync(file(0));
  await assert.rejects(cache.read(routes[1], md));
  renameSync(file(0) + ".original", file(0));
  assert.match((await cache.read(routes[0], md)).body.toString(), /First/);
  renameSync(root, root + ".original");
  mkdirSync(join(root, ".git"), { recursive: true });
  for (let i = 0; i < 2; i++) await assert.rejects(cache.read(routes[0], md), /replaced/);
});

test("the 4 MiB response cache evicts the least recently used body", async (t) => {
  const { routes, options, events, file } = fixture(t, 5);
  for (const i of routes.keys()) writeFileSync(file(i), "x".repeat(1024 * 1024));
  const cache = mock(options);
  for (const i of [0, 1, 2, 3, 0, 4, 0, 1]) await cache.read(routes[i], md);
  assert.deepEqual(
    events.slice(-2).map((e) => e.kind),
    ["hit", "miss"],
  );
});

test(
  "Blood Web refresh uses one URL, exact lengths, shared digests and no stale fallback",
  { skip: !process.env.BLOOD_WEB_BIN && "Set BLOOD_WEB_BIN", timeout: 15000 },
  async (t) => {
    const { root, file, options, routes, events } = fixture(t);
    const signal = new AbortController();
    const ready = Promise.withResolvers();
    const running = serve(
      { ...options, signal: signal.signal, webBin: process.env.BLOOD_WEB_BIN },
      ready.resolve,
    );
    t.after(async () => {
      signal.abort();
      await running;
    });
    const url = await Promise.race([running, ready.promise]);
    assert.match((await readPage(url, root, routes[0])).toString(), /First/);
    const first = await fetch(url + routes[0]);
    assert.equal(first.headers.get("cache-control"), "private, no-store");
    assert.equal(
      Number(first.headers.get("content-length")),
      (await first.arrayBuffer()).byteLength,
    );
    const list = await fetch(url + "/llms.txt");
    assert.equal(list.status, 200);
    assert.match(await list.text(), /Title 0/);
    assert.equal((await fetch(url + "/guide/private")).status, 404);
    writeFileSync(file(0), "# New title\nSecond\n");
    await Promise.all(
      routes.map(async (route, i) =>
        assert.match((await readPage(url, root, route)).toString(), i ? /First/ : /Second/),
      ),
    );
    assert.match(await (await fetch(url + "/")).text(), /New title/);
    assert.equal(events.filter((e) => e.kind === "refresh").length, 2);
    renameSync(file(0), file(0) + ".original");
    assert.equal((await fetch(url + routes[0])).status, 503);
    await assert.rejects(readPage(url, root, routes[0]));
    renameSync(file(0) + ".original", file(0));
    assert.match((await readPage(url, root, routes[0])).toString(), /Second/);
  },
);

test("a second edit during refresh reaches concurrent readers without a new launch", async (t) => {
  const { options, routes, file } = fixture(t);
  let launches = 0;
  let refreshes = 0;
  options.onCache = (event) => {
    if (event.kind === "refresh" && ++refreshes === 2) writeFileSync(file(0), "Third");
  };
  const cache = projectCache(options, async ({ pages }) => {
    launches++;
    return { close: async () => {}, read: async () => Buffer.from(pages[0].markdown) };
  });
  await cache.update();
  writeFileSync(file(0), "Second");
  const reads = await Promise.all([cache.read(routes[0], md), cache.read(routes[0], md)]);
  for (const item of reads) assert.equal(item.body.toString(), "Third");
  assert.equal(refreshes, 3);
  assert.equal(launches, 1);
});

test("a pending original read cannot refill the cache after a newer edit", async (t) => {
  const { options, routes, file } = fixture(t);
  const started = Promise.withResolvers();
  const release = Promise.withResolvers();
  const cache = projectCache(options, async ({ pages }) => ({
    close: async () => {},
    read: async () => {
      started.resolve();
      await release.promise;
      return Buffer.from(pages[0].markdown);
    },
  }));
  const first = cache.read(routes[0], md);
  await started.promise;
  writeFileSync(file(0), "Second");
  const current = await cache.read(routes[0], md);
  assert.equal(current.body.toString(), "Second");
  release.resolve();
  await assert.rejects(first, /changed during read/);
  assert.equal(await cache.read(routes[0], md), current);
});

const binDir = process.env.KNOWLEDGE_BIN_DIR;
test(
  "changed Flywheel issue, launch inputs and revoked workspace bindings take effect in the same session",
  { skip: !binDir && "Set KNOWLEDGE_BIN_DIR" },
  async (t) => {
    const { home, root, options, routes, events } = fixture(t);
    const before = process.env;
    process.env = {
      HOME: home,
      PATH: "/usr/bin:/bin:/usr/sbin:/sbin",
      GIT_CONFIG_NOSYSTEM: "1",
      GIT_CONFIG_GLOBAL: "/dev/null",
      CHECKOUTS_DIR: join(home, "work"),
      CHECKOUTS_STATE: join(home, "state"),
      ISSUES_HOME: join(home, "issues"),
      AGENT_KEYCHAIN: "/usr/bin/false",
      OMP_BIN: "/usr/bin/false",
      BEADS_DIR: join(root, ".beads"),
    };
    t.after(() => {
      process.env = before;
    });
    const run = (exe, ...args) =>
      execFileSync(exe === "git" ? exe : join(binDir, exe), args, {
        cwd: root,
        encoding: "utf8",
        timeout: 20000,
      }).trim();
    run("git", "init", "-q");
    writeFileSync(join(root, "fixture"), "inert\n");
    run("git", "add", "fixture");
    run(
      "git",
      "-c",
      "user.name=Fixture",
      "-c",
      "user.email=test@example.invalid",
      "commit",
      "-qm",
      "fixture",
    );
    const checkout = "fixture",
      watch = "sample/repo";
    const copy = JSON.parse(
      run("checkout", "--json", "new", root, "--copy", "--name", checkout, "--rev", "HEAD"),
    ).checkout.path;
    run("issues", "watch", watch, "--dir", root);
    run("flywheel", "init", "--prefix", "fx");
    const id = run("flywheel", "create", "Placeholder", "--silent");
    const cache = mock({ ...options, binDir, checkout, watch, issueIds: [id] });
    const route = "/flywheel/" + id;
    const first = await cache.read(routes[0], md);
    assert.match((await cache.read(route, md)).body.toString(), /Placeholder/);
    run("flywheel", "update", id, "--title", "Selected title");
    assert.match((await cache.read(route, md)).body.toString(), /Selected title/);
    assert.deepEqual(events.filter((e) => e.kind === "refresh").at(-1).changed, [route]);
    assert.equal(await cache.read(routes[0], md), first);
    mkdirSync(join(copy, ".omp", "tools"), { recursive: true });
    assert.match((await cache.read("/checkout", md)).body.toString(), /OMP tools/);
    for (const source of [
      join(home, "state", checkout, "record.json"),
      join(home, "issues", "config.json"),
    ]) {
      renameSync(source, source + ".removed");
      await assert.rejects(cache.read(routes[0], md));
      renameSync(source + ".removed", source);
      assert.match((await cache.read(routes[0], md)).body.toString(), /First/);
    }
    // A stale record must not authorize an unrelated folder at the same path.
    renameSync(copy, copy + ".archived");
    mkdirSync(copy);
    await assert.rejects(cache.read(routes[0], md), /replaced/);
  },
);

test("independent projects, remapped HSM routes and updated skill generations stay isolated", async (t) => {
  const left = fixture(t),
    right = fixture(t);
  writeFileSync(right.file(0), "# Unrelated\n");
  const second = mock(right.options);
  const report = join(left.home, "review.json");
  const generation = (n) =>
    writeFileSync(
      report,
      JSON.stringify([
        {
          skill: "review",
          digest: "c".repeat(64),
          status: "verified",
          generation: n,
          counterexamples: [],
          action: "verify",
        },
      ]),
    );
  generation(1);
  const first = mock({ ...left.options, skillReport: report, slugs: ["review"] });
  const route = left.routes[0];
  const read = async (cache, path) => (await cache.read(path, md)).body.toString();
  assert.match(await read(second, route), /Unrelated/);
  assert.match(await read(first, route), /Title 0/);
  assert.match(await read(first, "/skills/review"), /Generation 1/);
  generation(2);
  assert.match(await read(first, "/skills/review"), /Generation 2/);
  assert.deepEqual(left.events.filter((e) => e.kind === "refresh").at(-1).changed, [
    "/skills/review",
  ]);
  // Same-size writes right after a read, often within one step of the file clock.
  for (let i = 0; i < 60; i++) {
    const n = (i % 9) + 1;
    generation(n);
    assert.match(await read(first, "/skills/review"), new RegExp("Generation " + n));
  }
  const manifest = join(left.options.docsRoot, "route-to-llm.json");
  writeFileSync(
    manifest,
    JSON.stringify(Object.fromEntries(left.routes.map((r) => [r, "/llm/doc1.md"]))),
  );
  assert.match(await read(first, route), /Title 1/);
  writeFileSync(manifest, "{}");
  await assert.rejects(first.read(route, md));
  assert.match(await read(second, route), /Unrelated/);
});
