import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

const BIN = process.env.AGENT_BIN ?? join(import.meta.dirname, "agent");

// Calls that name a group and then a key, both written out. `word` and `number`
// take what the command line gave first.
const PAIRS = [
  [1, /\.(?:word|number)\(/gu],
  [
    0,
    /(?:\.(?:value|yes|list|for_run|names_of|on_or|part|project_list|with)|\b(?:knob|knob_on|knob_number|knob_word|run_setting|run_allows|run_words|memory_yes|tool_words|flag|count_of|object))\(/gu,
  ],
];
// Calls whose group is their own, and which argument is the key.
const KEYS = {
  tui_yes: ["tui", 1],
  embeds_wanted: ["tui", 1],
  sized: ["tui", 1],
  switched: ["browser", 1],
  start_image: ["images", 1],
  start_dev: ["dev", 1],
  task_yes: ["task", 1],
  said: ["task", 1],
  digest_number: ["digest", 1],
  start_tiny_word: ["providers", 1],
  hind_word: ["hindsight", 2],
  hind_number: ["hindsight", 2],
  by_kind: ["task", 1],
  sharp: ["sharpshooter", 1],
};

/** The arguments of the call whose `(` ends before `at`. */
function args(source, at) {
  const found = [""];
  for (let k = at, depth = 1, quoted = false; k < source.length; k += 1) {
    const c = source[k];
    if (quoted) {
      if (c === "\\") {
        found[found.length - 1] += c + source[(k += 1)];
        continue;
      }
      quoted = c !== '"';
    } else if (c === '"') quoted = true;
    else if ("([{".includes(c)) depth += 1;
    else if (")]}".includes(c)) {
      depth -= 1;
      if (depth === 0) break;
    } else if (c === "," && depth === 1) {
      found.push("");
      continue;
    }
    found[found.length - 1] += c;
  }
  return found.map((a) => /^"([A-Za-z][\w.-]*)?"$/u.exec(a.trim())).map((m) => m && (m[1] ?? ""));
}

function asked() {
  const names = new Set();
  for (const entry of readdirSync(import.meta.dirname, { withFileTypes: true })) {
    const file = entry.name;
    if (!entry.isFile() || !file.endsWith(".blood")) continue;
    if (file.endsWith("_tests.blood") || file === "start_checks.blood") continue;
    const source = readFileSync(join(import.meta.dirname, file), "utf8");
    for (const [skip, call] of PAIRS)
      for (const m of source.matchAll(call)) {
        const a = args(source, m.index + m[0].length).slice(skip);
        const k = a.findIndex((x, n) => x !== null && a[n + 1]);
        if (k < 0) continue;
        // `shellPath.shellPath` names a setting of its own; `voice.voice` is a
        // key of its group.
        const own = !a[k] || (a[k] === a[k + 1] && a[k] !== "voice");
        names.add(own ? a[k + 1] : `${a[k]}.${a[k + 1]}`);
      }
    for (const [name, [group, n]] of Object.entries(KEYS))
      for (const m of source.matchAll(new RegExp(`(?<!fn )(?<![\\w.])${name}\\(`, "gu"))) {
        const key = args(source, m.index + m[0].length)[n];
        if (key) names.add(`${group}.${key}`);
      }
  }
  return [...names].sort();
}

test("every setting a reader asks for is a known name", (t) => {
  const root = mkdtempSync(join(tmpdir(), "names-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const env = { ...process.env, HOME: root, AGENT_CONFIG: join(root, "config") };
  const names = asked();
  assert.ok(names.length > 500, `the scan found ${names.length}`);
  const unknown = names.filter((name) => {
    try {
      execFileSync(BIN, ["config", "get", name], { cwd: root, env, stdio: "pipe" });
    } catch (e) {
      return String(e.stderr).includes("Unknown setting");
    }
    return false;
  });
  assert.deepEqual(unknown, [], "add them to START_OURS in start_checks.blood");
});
