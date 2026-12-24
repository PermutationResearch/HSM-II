#!/usr/bin/env node
// Summarises what the Company OS Tern plugin is actually used for: palette
// actions, cockpit keys and Carly tools, from the local usage log that
// integrations/tern-companyos/usage.luau writes. Lists every action that was
// never used in the window, which is the evidence for cutting it.
//
//   node scripts/company-os-tern-usage.mjs [--days N] [--dir PATH] [--json]
//
// Read-only. The log holds only event names and times.

import { existsSync, readdirSync, readFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const PLUGIN_DIR = join(
  dirname(fileURLToPath(import.meta.url)),
  "..",
  "integrations",
  "tern-companyos",
);
const DAY_SECONDS = 86400;

export function defaultUsageDir(env = process.env) {
  const config = env.TERN_CONFIG_DIR || join(homedir(), "Library", "Application Support", "Tern");
  return join(config, "plugin-data", "companyos", "usage");
}

// The host half's modules that record events: the cockpit's and the Today block's.
const HOST_MODULES = ["host.luau", "today.luau"];

// The plugin's source, as `knownEvents` takes it.
export function readPluginSources(pluginDir) {
  return {
    windowSource: readFileSync(join(pluginDir, "window.luau"), "utf8"),
    hostSource: HOST_MODULES.map((name) => readFileSync(join(pluginDir, name), "utf8")).join("\n"),
  };
}

// Every event the plugin can record, read from its source so a new palette
// action or Carly tool shows up as "never used" without editing this script.
export function knownEvents(windowSource, hostSource) {
  const events = new Set();
  for (const match of windowSource.matchAll(/palette_command\(\{\s*id = "([^"]+)"/g)) {
    events.add(`palette:${match[1]}`);
  }
  for (const match of windowSource.matchAll(/carly_export\("([^"]+)"/g)) {
    events.add(`carly:${match[1]}`);
  }
  for (const match of hostSource.matchAll(/usage\.record\("host", "([^"]+)"\)/g)) {
    events.add(match[1]);
  }
  return [...events].sort();
}

// Lines are {"t": epoch seconds, "e": event}; anything else is skipped.
export function parseEvents(text) {
  const events = [];
  for (const line of text.split("\n")) {
    if (!line.trim()) continue;
    try {
      const value = JSON.parse(line);
      if (typeof value.e === "string" && Number.isFinite(value.t))
        events.push({ t: value.t, e: value.e });
    } catch {
      // A torn last line from an interrupted write.
    }
  }
  return events;
}

export function summarize(events, known, { now, days }) {
  const since = now - days * DAY_SECONDS;
  const counts = new Map();
  for (const { t, e } of events) {
    if (t < since || t > now) continue;
    const entry = counts.get(e) ?? { event: e, count: 0, last: 0 };
    entry.count += 1;
    entry.last = Math.max(entry.last, t);
    counts.set(e, entry);
  }
  const used = [...counts.values()].sort(
    (a, b) => b.count - a.count || b.last - a.last || a.event.localeCompare(b.event),
  );
  const unused = known.filter((event) => !counts.has(event));
  const total = used.reduce((sum, entry) => sum + entry.count, 0);
  return { days, since, total, used, unused };
}

export function readUsageDir(dir) {
  if (!existsSync(dir)) return [];
  const events = [];
  for (const name of readdirSync(dir)) {
    if (name.endsWith(".jsonl")) events.push(...parseEvents(readFileSync(join(dir, name), "utf8")));
  }
  return events;
}

function ago(seconds) {
  if (seconds < 3600) return `${Math.max(1, Math.round(seconds / 60))}m ago`;
  if (seconds < DAY_SECONDS) return `${Math.round(seconds / 3600)}h ago`;
  return `${Math.round(seconds / DAY_SECONDS)}d ago`;
}

export function render(summary, now) {
  const lines = [`Company OS in Tern — last ${summary.days} days, ${summary.total} events`, ""];
  if (summary.used.length === 0) {
    lines.push("Nothing recorded yet. Use the plugin for a while, then run this again.");
  } else {
    const width = Math.max(...summary.used.map((entry) => entry.event.length));
    for (const entry of summary.used) {
      lines.push(
        `  ${String(entry.count).padStart(4)}  ${entry.event.padEnd(width)}  ${ago(now - entry.last)}`,
      );
    }
  }
  if (summary.unused.length > 0) {
    lines.push("", `Never used in this window (${summary.unused.length}):`);
    for (const event of summary.unused) lines.push(`        ${event}`);
  }
  return lines.join("\n");
}

function main(argv) {
  let days = 14;
  let dir = defaultUsageDir();
  let json = false;
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--days") days = Number(argv[++index]);
    else if (arg === "--dir") dir = argv[++index];
    else if (arg === "--json") json = true;
    else {
      console.error(
        `unknown argument: ${arg}\nusage: company-os-tern-usage.mjs [--days N] [--dir PATH] [--json]`,
      );
      return 2;
    }
  }
  if (!Number.isFinite(days) || days <= 0) {
    console.error("--days must be a positive number");
    return 2;
  }
  const sources = readPluginSources(PLUGIN_DIR);
  const known = knownEvents(sources.windowSource, sources.hostSource);
  const now = Math.floor(Date.now() / 1000);
  const summary = summarize(readUsageDir(dir), known, { now, days });
  console.log(json ? JSON.stringify({ dir, ...summary }, null, 2) : render(summary, now));
  return 0;
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  process.exitCode = main(process.argv.slice(2));
}
