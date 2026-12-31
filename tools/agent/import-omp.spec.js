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
echo '{"models":[{"provider":"demo","id":"team/model:tag","name":"Shared model","thinking":["low","high","high","canary"],"headers":{"auth":"canary"},"cost":{"input":1,"output":2,"extra":"canary"}},{"provider":"old","id":"disabled"},{"provider":"ollama","id":"small","contextWindow":8192}]}'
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
  expect(c.ompImport.models[0].thinking).toEqual(["low", "high"]);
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

test("refresh updates the signed-in inventory without applying omp preferences", () => {
  const p = profile();
  const path = join(p.folder, "config.json");
  const preferences = {
    chat: { engine: "omp", model: "ollama/small", think: "max", cycle: ["ollama/small"] },
    modelRoles: { default: "ollama/small" },
    theme: { dark: "mine" },
    disabledProviders: ["old"],
  };
  writeFileSync(path, JSON.stringify({ ...preferences, ompImport: { providers: [], models: [] } }));
  expect(sync({ ...p, refresh: true }).active).toBe(2);
  const { ompImport, ...saved } = JSON.parse(readFileSync(path, "utf8"));
  expect(saved).toEqual(preferences);
  expect(ompImport.providers[0].accounts).toBe(2);
  expect(ompImport.models[0].id).toBe("demo/team/model:tag");
  expect(JSON.stringify(ompImport)).not.toContain("canary");
  expect(sync({ ...p, refresh: true }).changed).toBe(false);
});

test("imports omp thinking visibility only when explicitly configured", () => {
  const p = profile();
  const target = join(p.folder, "config.json");
  writeFileSync(target, JSON.stringify({ chat: { hide_thinking: true } }));
  sync(p);
  expect(JSON.parse(readFileSync(target, "utf8")).chat.hide_thinking).toBe(true);
  writeFileSync(
    join(p.folder, "config.yml"),
    "hideThinkingBlock: false\nexpandThinkingBlocks: true\nproseOnlyThinking: true\ncomposer:\n  tokenRate: true\n  providerIcon: true\nstatusLine:\n  compactThinkingLevel: false\nread:\n  toolResultPreview: false\ndisplay:\n  toolActivity: concise\n",
  );
  sync(p);
  const { chat, composer, read, display, statusLine } = JSON.parse(readFileSync(target, "utf8"));
  expect(composer.tokenRate).toBe(true);
  expect(composer.providerIcon).toBe(true);
  expect(statusLine.compactThinkingLevel).toBe(false);
  expect(read.toolResultPreview).toBe(false);
  expect(display.toolActivity).toBe("concise");
  expect(chat.hide_thinking).toBe(false);
  expect(chat.expand_thinking).toBe(true);
  expect(chat.prose_only_thinking).toBe(true);
});

test("refresh keeps OMP role suggestions and thinking defaults separate from usage and routing", () => {
  const p = profile();
  const path = join(p.folder, "config.json");
  const prefs = { modelRoles: { default: "demo/team/model:tag" }, chat: { engine: "local" } };
  writeFileSync(path, JSON.stringify(prefs));
  const bin = readFileSync(p.bin, "utf8");
  writeFileSync(
    p.bin,
    bin.replace('{"models":[', '{"models":[{"provider":"openai-codex","id":"gpt-6.3-astra"},'),
  );
  sync({ ...p, refresh: true });
  const { ompImport, ...rest } = JSON.parse(readFileSync(path, "utf8"));
  expect(rest).toEqual(prefs);
  expect(ompImport.suggestedAdvisor).toBe("openai-codex/gpt-6.3-astra");
  expect(ompImport.recent).toEqual(["demo/team/model:tag"]);
  expect(ompImport.defaultThinkingLevel).toBe("high");
  writeFileSync(
    join(p.folder, "config.yml"),
    "defaultThinkingLevel: low\ndisabledProviders: [openai-codex]\n",
  );
  sync({ ...p, refresh: true });
  const next = JSON.parse(readFileSync(path, "utf8")).ompImport;
  expect(next.suggestedAdvisor).toBeUndefined();
  expect(next.defaultThinkingLevel).toBe("low");
});
