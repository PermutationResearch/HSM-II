import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir, availableParallelism } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const runner =
  process.env.HSM_SERVICE_TEST_FIXTURE ??
  fileURLToPath(new URL("./service-tests.sh", import.meta.url));

function scratch(t) {
  const directory = mkdtempSync(join(tmpdir(), "service-tests-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  return directory;
}

function fixture(root, name, { bun = false, fail = false, dependencies = false } = {}) {
  const directory = join(root, name);
  mkdirSync(directory);
  writeFileSync(
    join(directory, "package.json"),
    JSON.stringify({
      name,
      private: true,
      type: "module",
      ...(bun ? { packageManager: "bun@1.4.4" } : {}),
      ...(dependencies ? { dependencies: { "missing-fixture": "1.0.0" } } : {}),
      scripts: {
        pretest: "node lifecycle.mjs pre",
        test: "node run-tests.mjs",
        posttest: "node lifecycle.mjs post",
      },
    }),
  );
  if (bun) writeFileSync(join(directory, "bun.lock"), "{}");
  writeFileSync(
    join(directory, "lifecycle.mjs"),
    `import fs from 'node:fs'; fs.appendFileSync(process.env.SERVICE_EVENTS,JSON.stringify({kind:process.argv[2],package:${JSON.stringify(name)}})+'\\n');`,
  );
  writeFileSync(
    join(directory, "run-tests.mjs"),
    `
    import fs from 'node:fs'; import {spawnSync} from 'node:child_process';
    const event=phase=>fs.appendFileSync(process.env.SERVICE_EVENTS,JSON.stringify({kind:'package-'+phase,package:${JSON.stringify(name)},flags:process.execArgv,options:process.env.NODE_OPTIONS,agent:process.env.npm_config_user_agent})+'\\n');
    event('start');
    const result=spawnSync('node',['--test',...Array.from({length:6},(_,i)=>'case-'+i+'.test.mjs')],{stdio:'inherit'});
    event('end'); process.exit(result.status??1);
  `,
  );
  for (let index = 0; index < 6; index++) {
    writeFileSync(
      join(directory, `case-${index}.test.mjs`),
      `
      import fs from 'node:fs'; import test from 'node:test'; import {setTimeout as delay} from 'node:timers/promises';
      const event=phase=>fs.appendFileSync(process.env.SERVICE_EVENTS,JSON.stringify({kind:'case-'+phase,package:${JSON.stringify(name)},index:${index},flags:process.execArgv})+'\\n');
      test(${JSON.stringify(`${name} case ${index}`)},async()=>{event('start');try{await delay(40);${fail && index === 0 ? 'throw new Error("injected package failure");' : ""}}finally{event('end')}});
    `,
    );
  }
  return directory;
}

function execute(root, directories) {
  const log = join(root, "events.jsonl");
  const result = spawnSync("sh", [runner, ...directories], {
    env: {
      ...process.env,
      SERVICE_EVENTS: log,
      NODE_TEST_CONTEXT: "child-v8",
      NODE_OPTIONS: `${process.env.NODE_OPTIONS ?? ""} --stack-trace-limit=17`,
    },
    encoding: "utf8",
  });
  assert.ifError(result.error);
  assert.ok(existsSync(log), result.stdout + result.stderr);
  return {
    ...result,
    events: readFileSync(log, "utf8").split("\n").filter(Boolean).map(JSON.parse),
  };
}

test("package and Node concurrency stay within cores while failures preserve queued suites", (t) => {
  const root = scratch(t);
  const names = ["bun-failure", "npm-first", "bun-last", "npm-last"];
  const directories = names.map((name, index) =>
    fixture(root, name, { bun: index % 2 === 0, fail: index === 0 }),
  );
  const result = execute(root, directories);
  assert.equal(result.status, 1, result.stdout + result.stderr);
  assert.match(result.stdout + result.stderr, /injected package failure/);
  const starts = result.events.filter((event) => event.kind === "package-start");
  assert.deepEqual(starts.map((event) => event.package).sort(), [...names].sort());
  assert.deepEqual(
    result.events
      .filter((event) => event.kind === "case-start")
      .map((event) => `${event.package}:${event.index}`)
      .sort(),
    names.flatMap((name) => Array.from({ length: 6 }, (_, index) => `${name}:${index}`)).sort(),
    "every real case must run exactly once",
  );
  const cores = availableParallelism();
  const parallelism = Math.min(2, cores);
  const allocated = Math.floor(cores / parallelism);
  for (const event of starts) {
    assert.ok(event.flags.includes(`--test-concurrency=${allocated}`), JSON.stringify(event));
    assert.ok(
      event.options.includes("--stack-trace-limit=17"),
      "inherited options must remain intact",
    );
    assert.match(event.agent, event.package.startsWith("bun-") ? /^bun\// : /^npm\//);
  }
  for (const event of result.events.filter((entry) => entry.kind === "case-start")) {
    assert.ok(event.flags.includes(`--test-concurrency=${allocated}`), JSON.stringify(event));
  }
  let packages = 0;
  let cases = 0;
  let maxPackages = 0;
  let maxCases = 0;
  for (const event of result.events) {
    if (event.kind === "package-start") packages++;
    if (event.kind === "package-end") packages--;
    if (event.kind === "case-start") cases++;
    if (event.kind === "case-end") cases--;
    maxPackages = Math.max(maxPackages, packages);
    maxCases = Math.max(maxCases, cases);
    assert.ok(packages >= 0 && packages <= parallelism, `active packages: ${packages}`);
    assert.ok(cases >= 0 && cases <= cores, `active Node workers: ${cases}`);
  }
  assert.equal(packages, 0);
  assert.equal(cases, 0);
  t.diagnostic(
    `observed at most ${maxPackages} packages and ${maxCases} Node workers across ${cores} allocated cores`,
  );
  for (const name of names) {
    assert.equal(
      result.events.filter((event) => event.package === name && event.kind === "pre").length,
      1,
    );
    assert.equal(
      result.events.filter((event) => event.package === name && event.kind === "post").length,
      name === "bun-failure" ? 0 : 1,
    );
  }
});

test("missing dependencies remain a failure without preventing another package's tests", (t) => {
  const root = scratch(t);
  const missing = fixture(root, "missing", { bun: true, dependencies: true });
  const valid = fixture(root, "valid");
  const invalid = join(root, "invalid");
  mkdirSync(invalid);
  writeFileSync(join(invalid, "package.json"), "{");
  const noTest = join(root, "no-test");
  mkdirSync(noTest);
  writeFileSync(join(noTest, "package.json"), '{"scripts":{}}');
  const result = execute(root, [missing, invalid, noTest, join(root, "no-manifest"), valid]);
  assert.equal(result.status, 1, result.stdout + result.stderr);
  assert.match(result.stderr, /has no node_modules/);
  assert.match(result.stderr, /bun install --cwd \S+ --frozen-lockfile/);
  assert.ok(result.stderr.includes(`${invalid}:`), "invalid manifests must remain a failure");
  assert.deepEqual(
    result.events.filter((event) => event.kind === "package-start").map((event) => event.package),
    ["valid"],
  );
  assert.equal(result.events.filter((event) => event.kind === "case-start").length, 6);
});

test("an existing Bun lock selects Bun when packageManager is absent", (t) => {
  const root = scratch(t);
  const directory = fixture(root, "bun-lock-only", { bun: true });
  const manifest = join(directory, "package.json");
  const metadata = JSON.parse(readFileSync(manifest, "utf8"));
  delete metadata.packageManager;
  writeFileSync(manifest, JSON.stringify(metadata));
  const result = execute(root, [directory]);
  assert.equal(result.status, 0, result.stdout + result.stderr);
  const starts = result.events.filter((event) => event.kind === "package-start");
  assert.equal(starts.length, 1);
  assert.match(starts[0].agent, /^bun\//);
  assert.equal(result.events.filter((event) => event.kind === "case-start").length, 6);
});
