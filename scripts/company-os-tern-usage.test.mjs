import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { knownEvents, parseEvents, summarize } from "./company-os-tern-usage.mjs";

const pluginDir = join(dirname(fileURLToPath(import.meta.url)), "..", "integrations", "tern-companyos");

test("known events cover every palette action, Carly tool and cockpit event in the plugin", () => {
  const known = knownEvents(
    readFileSync(join(pluginDir, "window.luau"), "utf8"),
    readFileSync(join(pluginDir, "host.luau"), "utf8"),
  );
  assert.equal(known.filter((event) => event.startsWith("palette:")).length, 21, "21 palette actions");
  assert.equal(known.filter((event) => event.startsWith("carly:")).length, 16, "16 Carly exports");
  assert.ok(known.includes("palette:readiness-cockpit"), "the cockpit's palette action");
  assert.ok(known.includes("cockpit:key:approvals"), "a cockpit key from host.luau");
  assert.ok(known.includes("cockpit:click:refresh"), "the cockpit refresh click");
});

test("summary counts events inside the window and lists known events never used", () => {
  const now = 1_000_000;
  const events = parseEvents(
    [
      JSON.stringify({ t: now - 60, e: "palette:agentchat" }),
      JSON.stringify({ t: now - 120, e: "palette:agentchat" }),
      JSON.stringify({ t: now - 30, e: "carly:status" }),
      JSON.stringify({ t: now - 20 * 86400, e: "palette:doctor" }),
      '{"t": 5, "e"', // torn last line
    ].join("\n"),
  );
  assert.equal(events.length, 4, "the torn line is skipped");
  const summary = summarize(events, ["palette:agentchat", "palette:doctor", "carly:status", "carly:open"], { now, days: 14 });
  assert.deepEqual(
    summary.used.map((entry) => [entry.event, entry.count]),
    [["palette:agentchat", 2], ["carly:status", 1]],
    "ranked by count; the 20-day-old event is outside the window",
  );
  assert.deepEqual(summary.unused, ["palette:doctor", "carly:open"], "used outside the window counts as unused");
  assert.equal(summary.total, 3);
});
