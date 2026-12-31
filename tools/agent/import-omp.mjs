#!/usr/bin/env bun
// Import the selector, never the keyring. The omp engine uses the original
// provider definitions, account rotation, OAuth refresh and custom endpoints.
import { Database } from "bun:sqlite";
import { execFileSync } from "node:child_process";
import { existsSync, lstatSync, mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";

const provider = /^[a-zA-Z0-9_.-]+$/;
const model = /^[a-zA-Z0-9_.-]+\/[a-zA-Z0-9_:.+@/-]+$/;
const clean = (s, re) => typeof s === "string" && re.test(s);
const record = (x) => x && typeof x === "object" && !Array.isArray(x);
const strings = (v, re) => (Array.isArray(v) ? v.filter((s) => clean(s, re)) : []);
function roles(source) {
  const out = {};
  for (const [key, value] of Object.entries(source ?? {})) {
    if (!clean(key, provider) || key === "__proto__") continue;
    if (clean(value, model)) out[key] = value;
    else if (strings(value, model).length) out[key] = strings(value, model);
  }
  return out;
}
// OMP 19.9 catalog roleDefaults.advisor. These are browser badges only.
// Use exact selectors before bare ids and never route requests via a suggestion.
const advisorSelectors = [
  "stencil/openai/gpt-6.3-astra",
  "openai-codex/gpt-6.3-astra",
  "openai-codex/gpt-6.2-sol",
  "gpt-6.2-sol",
  "anthropic/claude-fable-5-2",
  "claude-fable-5-2",
  "claude-fable-5.2",
  "fable-5.2",
  "fable-5-2",
];
function suggestedAdvisor(ids) {
  for (const selector of advisorSelectors) {
    const match = ids.find((id) =>
      selector.includes("/") ? id === selector : id.slice(id.indexOf("/") + 1) === selector,
    );
    if (match) return match;
  }
}
function catalog(folder, bin, settings) {
  const raw = execFileSync(bin, ["models", "--json", "--no-extensions"], {
    cwd: tmpdir(),
    stdio: ["ignore", "pipe", "pipe"],
    timeout: 30000,
    maxBuffer: 32 * 1024 * 1024,
  });
  const disabled = new Set(strings(settings.disabledProviders, provider));
  const providers = new Map(),
    models = new Map();
  const entry = (id) => {
    if (!providers.has(id))
      providers.set(id, {
        id,
        accounts: 0,
        disabled: 0,
        local: ["ollama", "lm-studio", "llama.cpp"].includes(id),
      });
    return providers.get(id);
  };
  const db = new Database(join(folder, "agent.db"), { readonly: true });
  try {
    // Do not query data, identities, salts, email addresses or usage history.
    for (const row of db
      .query(
        "SELECT provider, count(*) AS total, count(disabled_cause) AS inactive FROM auth_credentials GROUP BY provider",
      )
      .all()) {
      if (!clean(row.provider, provider)) continue;
      const p = entry(row.provider);
      p.disabled = disabled.has(p.id) ? row.total : row.inactive;
      p.accounts = row.total - p.disabled;
    }
    for (const item of JSON.parse(raw).models) {
      const id = item.provider + "/" + item.id;
      if (
        !clean(item.provider, provider) ||
        disabled.has(item.provider) ||
        !clean(id, model) ||
        id.includes("://")
      )
        continue;
      const p = entry(item.provider);
      if (!p.accounts && p.disabled) continue;
      const m = { id };
      if (clean(item.name, /^[^\p{C}|]{1,160}$/u)) m.name = item.name;
      if (Number.isSafeInteger(item.contextWindow) && item.contextWindow > 0)
        m.contextWindow = item.contextWindow;
      if (Array.isArray(item.thinking))
        m.thinking = [
          ...new Set(
            strings(item.thinking, /^(off|minimal|low|medium|high|xhigh|max|persistent)$/),
          ),
        ];
      const { input, output } = item.cost ?? {};
      if ([input, output].every((n) => Number.isFinite(n) && n >= 0)) m.cost = { input, output };
      models.set(id, m);
    }
    if (!models.size) throw Error("Empty catalog");
    const recent = db
      .query("SELECT model_key FROM model_usage ORDER BY last_used_at DESC")
      .all()
      .map((r) => r.model_key)
      .filter((key) => models.has(key));
    const order = strings(settings.modelProviderOrder, provider);
    const rank = (id) => (order.includes(id) ? order.indexOf(id) : order.length);
    const sorted = [...models.values()].sort(
      (a, b) => rank(a.id.split("/")[0]) - rank(b.id.split("/")[0]),
    );
    const level = settings.defaultThinkingLevel ?? "high";
    return {
      providers: [...providers.values()],
      models: sorted,
      suggestedAdvisor: suggestedAdvisor(sorted.map((m) => m.id)),
      defaultThinkingLevel: clean(
        level,
        /^(minimal|low|medium|high|xhigh|max|persistent|auto|off|none)$/,
      )
        ? level
        : undefined,
      recent,
    };
  } finally {
    db.close();
  }
}

function applyPreferences(next, settings, imported) {
  const chat = { ...next.chat, engine: "omp" };
  delete chat.model;
  for (const [key, field] of [
    ["hideThinkingBlock", "hide_thinking"],
    ["expandThinkingBlocks", "expand_thinking"],
    ["proseOnlyThinking", "prose_only_thinking"],
  ]) {
    if (typeof settings[key] === "boolean") chat[field] = settings[key];
  }
  const chosen = roles(settings.modelRoles);
  chosen.default ??= imported.recent[0] ?? imported.models[0].id;
  const first = [chosen.default].flat()[0];
  if (!imported.models.some((m) => m.id === first)) throw Error("Unavailable default");
  next.modelRoles = { ...next.modelRoles, ...chosen };
  for (const key of ["modelProviderOrder", "disabledProviders"])
    next[key] = strings(settings[key], provider);
  if (clean(settings.symbolPreset, /^(ascii|unicode|nerd)$/))
    next.symbolPreset = chat.symbolPreset = settings.symbolPreset;
  for (const key of ["light", "dark"]) {
    if (clean(settings.theme?.[key], provider))
      next.theme = { ...next.theme, [key]: settings.theme[key] };
  }
  if (typeof settings.composer?.tokenRate === "boolean")
    next.composer = { ...next.composer, tokenRate: settings.composer.tokenRate };
  if (typeof settings.composer?.providerIcon === "boolean")
    next.composer = { ...next.composer, providerIcon: settings.composer.providerIcon };
  if (typeof settings.statusLine?.compactThinkingLevel === "boolean")
    next.statusLine = {
      ...next.statusLine,
      compactThinkingLevel: settings.statusLine.compactThinkingLevel,
    };
  if (typeof settings.read?.toolResultPreview === "boolean")
    next.read = { ...next.read, toolResultPreview: settings.read.toolResultPreview };
  if (["hidden", "concise", "detailed", "full"].includes(settings.display?.toolActivity))
    next.display = { ...next.display, toolActivity: settings.display.toolActivity };
  if (clean(settings.composer?.shape, provider))
    next.composer = { ...next.composer, shape: settings.composer.shape };
  if (
    clean(
      settings.defaultThinkingLevel,
      /^(minimal|low|medium|high|xhigh|max|persistent|auto|off|none)$/,
    )
  )
    chat.think = settings.defaultThinkingLevel;
  // Never fall through to an unrelated alias from the local engine.
  const ids = imported.models.map((m) => m.id);
  const order = settings.cycleOrder ?? ["smol", "default", "slow"];
  const cycle = Array.isArray(order)
    ? order.flatMap((key) => chosen[key] ?? key).filter((id) => ids.includes(id))
    : [];
  chat.cycle = new Set(cycle).size > 1 ? [...new Set(cycle)] : ids;
  next.chat = chat;
}

export function sync({ folder, bin, dest, apply, refresh = false }) {
  const config = join(folder, "config.yml");
  const settings = existsSync(config) ? (Bun.YAML.parse(readFileSync(config, "utf8")) ?? {}) : {};
  const target = join(dest, "config.json");
  if (existsSync(target) && !lstatSync(target).isFile()) throw Error("Expected a regular file");
  const before = existsSync(target) ? readFileSync(target, "utf8") : null;
  const next = JSON.parse(before ?? "{}");
  if (!record(settings) || !record(next) || !record(next.chat ?? {}))
    throw Error("Invalid profile");
  const imported = catalog(folder, bin, settings);
  if (!refresh) applyPreferences(next, settings, imported);
  next.ompImport = imported;
  const after = JSON.stringify(next, null, 2) + "\n";
  if (apply && before !== after) {
    mkdirSync(dest, { recursive: true, mode: 0o700 });
    const backup = target + ".before-omp";
    const save = (path, data) => writeFileSync(path, data, { mode: 0o600, flag: "wx" });
    if (before !== null && !existsSync(backup)) save(backup, before);
    const temp = target + ".omp-" + process.pid;
    save(temp, after);
    renameSync(temp, target);
  }
  return {
    models: imported.models.length,
    providers: imported.providers.length,
    active: imported.providers.reduce((a, p) => a + p.accounts, 0),
    disabled: imported.providers.reduce((a, p) => a + p.disabled, 0),
    recent: imported.recent.length,
    changed: before !== after,
    applied: apply,
  };
}

if (import.meta.main) {
  if (
    process.argv.length > 3 ||
    !["--apply", "--refresh", "--dry-run", undefined].includes(process.argv[2])
  ) {
    console.error("Usage: blood-import-omp [--dry-run | --apply | --refresh]");
    process.exit(2);
  }
  const home = homedir();
  try {
    console.log(
      JSON.stringify(
        sync({
          folder: process.env.PI_CODING_AGENT_DIR || join(home, ".omp", "agent"),
          bin: process.env.OMP_BIN || "omp",
          dest:
            process.env.AGENT_CONFIG ||
            join(process.env.XDG_CONFIG_HOME || join(home, ".config"), "agent"),
          apply: process.argv[2] === "--apply" || process.argv[2] === "--refresh",
          refresh: process.argv[2] === "--refresh",
        }),
      ),
    );
  } catch {
    console.error(
      "Import failed. Check omp models --json, the active omp database, the default model and Blood config.json. No settings replaced.",
    );
    process.exitCode = 1;
  }
}
