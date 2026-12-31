// Reproducible local CLI + refresh measurements. No user project or provider.
import assert from "node:assert/strict";
import { execFile, execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, isAbsolute } from "node:path";
import { promisify } from "node:util";
import { readPage, serve } from "./server.mjs";

const run = promisify(execFile);
const { AGENT_BIN: agent, BLOOD_WEB_BIN: webBin, BASELINE_AGENT_BIN: old = agent } = process.env;
if (![agent, old, webBin].every((path) => path && isAbsolute(path))) {
  throw new Error("Set absolute AGENT_BIN, BLOOD_WEB_BIN and optionally BASELINE_AGENT_BIN");
}
const home = realpathSync.native(mkdtempSync(join(tmpdir(), "kb-bench-")));
const root = join(home, "fixture");
const env = {
  HOME: home,
  TMPDIR: home,
  PATH: "/usr/bin:/bin",
  GIT_CONFIG_NOSYSTEM: "1",
  AGENT_KEYCHAIN: "/usr/bin/false",
  OMP_BIN: "/usr/bin/false",
};

function report(name, times, extra = {}) {
  times.sort((a, b) => a - b);
  const p = (percent) => +times[Math.ceil(times.length * percent) - 1].toFixed(3);
  console.log(
    JSON.stringify({ name, n: times.length, medianMs: p(0.5), p95Ms: p(0.95), ...extra }),
  );
}
async function sample(name, n, read, check) {
  const times = [];
  for (let i = -2; i < n; i++) {
    const start = performance.now();
    const body = await read(i);
    const elapsed = performance.now() - start;
    check(body, i);
    if (i >= 0) times.push(elapsed);
  }
  report(name, times);
}

try {
  mkdirSync(join(root, ".git"), { recursive: true });
  mkdirSync(join(root, "llm"));
  const bin = join(home, "bin");
  execFileSync(process.execPath, [join(import.meta.dirname, "install.mjs"), bin], { env });
  const helper = join(bin, "blood-knowledge");
  const routes = Array.from({ length: 16 }, (_, i) => "/guide/p" + i);
  const file = (i) => join(root, "llm", i + ".md");
  writeFileSync(
    join(root, "route-to-llm.json"),
    JSON.stringify(Object.fromEntries(routes.map((name, i) => [name, "/llm/" + i + ".md"]))),
  );
  const content = (i) => "# Local guide\n\nrevision " + i + "\n" + "recovery test\n".repeat(250);
  routes.forEach((_, i) => writeFileSync(file(i), content(i)));

  for (const watchChanges of [false, true]) {
    const mode = watchChanges ? "watch" : "pinned";
    const events = [];
    const controller = new AbortController();
    let ready;
    const start = new Promise((resolve) => {
      ready = resolve;
    });
    const running = serve(
      {
        root,
        docsRoot: root,
        routes,
        watchChanges,
        webBin,
        signal: controller.signal,
        onCache: (e) => events.push(e),
      },
      ready,
    );
    try {
      const url = await Promise.race([running, start]);
      const local = { ...env, BLOOD_KNOWLEDGE_URL: url };
      const compare = (body) => assert.equal(body.toString(), content(0));
      await sample(
        mode + " warm scoped lookup",
        100,
        () => readPage(url, root, routes[0]),
        compare,
      );
      // Alternate execution order to avoid attributing cold disk access to one version.
      const versions = [
        { name: "helper", exe: old, env: { ...local, BLOOD_KNOWLEDGE_BIN: helper }, times: [] },
        { name: "native", exe: agent, env: local, times: [] },
      ];
      for (let i = -2; i < 25; i++) {
        for (const v of versions.reverse()) {
          const start = performance.now();
          const result = await run(v.exe, ["knowledge", routes[0]], {
            cwd: root,
            env: v.env,
            timeout: 10000,
          });
          const elapsed = performance.now() - start;
          compare(result.stdout);
          if (i >= 0) v.times.push(elapsed);
        }
      }
      for (const v of versions) {
        const memory = {};
        if (process.platform === "darwin") {
          const { stdout, stderr } = await run(
            "/usr/bin/time",
            ["-l", v.exe, "knowledge", routes[0]],
            { cwd: root, env: v.env, timeout: 10000 },
          );
          compare(stdout);
          memory.timeMaxRssBytes = Number(stderr.match(/(\d+)\s+maximum resident set size/)[1]);
        }
        report(mode + " " + v.name + " CLI", v.times, memory);
      }
      if (watchChanges) {
        await sample(
          "changed page to verified read",
          10,
          async (i) => {
            writeFileSync(file(1), content(50 + i));
            return readPage(url, root, routes[1]);
          },
          (body, i) => assert.equal(body.toString(), content(50 + i)),
        );
        compare(await readPage(url, root, routes[0]));
        const starts = events.filter((e) => e.kind === "startup");
        assert.equal(starts.length, 1, "An edit restarted Blood Web");
        const swaps = events.filter((e) => e.kind === "refresh").slice(1);
        assert.equal(swaps.length, 12);
        assert.ok(swaps.every((e) => e.changed.length === 1 && e.reused === routes.length));
        console.log(
          JSON.stringify({
            launches: starts.length,
            swaps: swaps.length,
            reusedPerSwap: swaps[0].reused,
            hits: events.filter((e) => e.kind === "hit").length,
            misses: events.filter((e) => e.kind === "miss").length,
          }),
        );
      }
    } finally {
      controller.abort();
      await running;
    }
  }
} finally {
  rmSync(home, { recursive: true, force: true });
}
