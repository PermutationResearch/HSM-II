import { test, expect, afterEach } from "bun:test";
import { Database } from "bun:sqlite";
import { existsSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { sync } from "./import-omp.mjs";

const dirs = [];
afterEach(() => {
  for (const d of dirs.splice(0)) rmSync(d, { recursive: true, force: true });
});
function profile() {
  const folder = mkdtempSync(join(tmpdir(), "omp-import-"));
  dirs.push(folder);
  const db = new Database(join(folder, "agent.db"));
  db.exec(`CREATE TABLE auth_credentials(provider TEXT, disabled_cause TEXT);
 INSERT INTO auth_credentials VALUES ('demo',NULL),('demo',NULL),('old','expired');
 CREATE TABLE model_usage(model_key TEXT,last_used_at INT);
 INSERT INTO model_usage VALUES ('demo/team/model:tag',1),('old/disabled',5);`);
  db.close();
  writeFileSync(
    join(folder, "config.yml"),
    "modelRoles:\n  default: demo/team/model:tag\n  tiny: ollama/small\nsymbolPreset: nerd\ntheme:\n  dark: dark-cosmos\ncomposer:\n  shape: band\ndev:\n  autoqaConsent: granted\napiKey: canary\n",
  );
  const bin = join(folder, "omp");
  writeFileSync(
    bin,
    `#!/bin/sh
test "$*" = "models --json --no-extensions" || exit 1
echo '{"models":[{"provider":"demo","id":"team/model:tag","name":"Shared model","headers":{"auth":"canary"},"cost":{"input":1,"output":2,"extra":"canary"}},{"provider":"old","id":"disabled"},{"provider":"ollama","id":"small","contextWindow":8192}]}'
`,
    { mode: 0o700 },
  );
  return { bin, folder, dest: folder, apply: true };
}
test("imports only public model fields, retains Blood settings and keeps a private original backup", () => {
  const p = profile(),
    path = join(p.folder, "config.json");
  const before = '{"chat":{"model":"old","vim":true},"dev":{"autoqaConsent":"denied"}}';
  writeFileSync(path, before);
  expect(sync({ ...p, apply: false }).models).toBe(2);
  expect(readFileSync(path, "utf8")).toBe(before);
  expect(existsSync(path + ".before-omp")).toBe(false);
  expect(sync(p)).toMatchObject({ active: 2, disabled: 1, models: 2, recent: 1, changed: true });
  const raw = readFileSync(path, "utf8");
  expect(raw).not.toContain("canary");
  const c = JSON.parse(raw);
  expect(c.chat).toEqual({
    engine: "omp",
    vim: true,
    symbolPreset: "nerd",
    cycle: ["demo/team/model:tag", "ollama/small"],
  });
  expect(c.dev.autoqaConsent).toBe("denied");
  expect(c.modelRoles.tiny).toBe("ollama/small");
  expect(c.theme.dark).toBe("dark-cosmos");
  expect(c.composer.shape).toBe("band");
  expect(c.ompImport.recent).toEqual(["demo/team/model:tag"]);
  expect(c.ompImport.models[0].cost).toEqual({ input: 1, output: 2 });
  expect(c.ompImport.providers[0].accounts).toBe(2);
  expect(sync(p).changed).toBe(false);
  expect(readFileSync(path + ".before-omp", "utf8")).toBe(before);
  for (const f of [path, path + ".before-omp"]) expect(statSync(f).mode & 0o777).toBe(0o600);
});
test("does not overwrite config when the catalog or configured default is unavailable", () => {
  const p = profile(),
    path = join(p.folder, "config.json");
  writeFileSync(path, "{}");
  writeFileSync(join(p.folder, "config.yml"), "modelRoles:\n  default: old/disabled\n");
  expect(() => sync(p)).toThrow();
  expect(() => sync({ ...p, bin: "/usr/bin/false" })).toThrow();
  expect(readFileSync(path, "utf8")).toBe("{}");
});
