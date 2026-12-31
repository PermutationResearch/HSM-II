// Join a local session's counters to one exact Flywheel issue. Neither prompts,
// page contents, issue titles nor gate notes are part of the resulting report.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { lstatSync, readFileSync, realpathSync } from "node:fs";
import { dirname, isAbsolute, join, resolve } from "node:path";
import { projectPages } from "./project.mjs";

const counters = [
  "lookup_us",
  "page_bytes",
  "context_bytes",
  "input_tokens",
  "output_tokens",
  "cached_tokens",
];
const invalid = () => {
  throw new Error("Invalid knowledge session metrics");
};

function readTurns(log, project) {
  if (!log || !isAbsolute(log) || realpathSync.native(log) !== resolve(log)) {
    throw new Error("Select an absolute session log without links");
  }
  const stat = lstatSync(log);
  if (!stat.isFile() || stat.size > 4 * 1024 * 1024)
    throw new Error("Expected a regular log up to 4 MiB");
  const text = new TextDecoder("utf-8", { fatal: true }).decode(readFileSync(log));
  const turns = new Map();
  for (const line of text.split("\n")) {
    if (!line) continue;
    if (line.length > 4096) invalid();
    let event;
    try {
      event = JSON.parse(line);
    } catch {
      invalid();
    }
    if (typeof event?.project !== "string" || !/^[a-f0-9]{64}$/.test(event.project)) invalid();
    if (event.project !== project) continue;
    if (typeof event.id !== "string" || !/^\d{1,20}$/.test(event.id)) invalid();
    if (Object.hasOwn(event, "rating")) {
      const turn = turns.get(event.id);
      if (
        !turn ||
        turn.rating ||
        !["useful", "miss"].includes(event.rating) ||
        Object.hasOwn(event, "route")
      )
        invalid();
      turn.rating = event.rating;
    } else {
      if (turns.has(event.id) || typeof event.route !== "string" || typeof event.ok !== "boolean")
        invalid();
      for (const key of counters)
        if (!Number.isSafeInteger(event[key]) || event[key] < 0) invalid();
      turns.set(event.id, event);
    }
  }
  if (!turns.size) throw new Error("No knowledge turns from the selected project");
  return turns.values();
}

function readMetrics(log, project, route) {
  const totals = Object.fromEntries(counters.map((key) => [key, 0]));
  const ratings = { useful: 0, miss: 0, unrated: 0 };
  let asks = 0;
  let completed = 0;
  for (const turn of readTurns(log, project)) {
    if (turn.route !== route) continue;
    asks++;
    if (turn.ok) completed++;
    ratings[turn.rating || "unrated"]++;
    for (const key of counters) {
      totals[key] += turn[key];
      if (!Number.isSafeInteger(totals[key])) invalid();
    }
  }
  return { asks, completed, ratings, totals };
}

// Report history separately from gates applicable to the current status.
// A historical pass can lapse when the issue moves. Only Flywheel evaluates it.
function gates(bin, root, issue, status) {
  const result = spawnSync(join(bin, "flywheel"), ["--json", "gate", "list", issue], {
    cwd: bin,
    env: {
      HOME: process.env.HOME,
      PATH: "/usr/bin:/bin",
      BEADS_DIR: join(root, ".beads"),
      AGENT_PROJECT_MODE: "isolated",
    },
    encoding: "utf8",
    stdio: ["ignore", "pipe", "ignore"],
    timeout: 30_000,
    maxBuffer: 4 * 1024 * 1024,
  });
  if (result.status !== 0) throw new Error("Cannot read Flywheel gate results");
  let list;
  try {
    list = JSON.parse(result.stdout);
  } catch {
    throw new Error("Invalid Flywheel gate response");
  }
  if (
    list?.issue_id !== issue ||
    list.current_status !== status ||
    !Array.isArray(list.history) ||
    !Array.isArray(list.gated_transitions) ||
    list.history.some((row) => row?.issue_id !== issue || typeof row.passed !== "boolean") ||
    list.gated_transitions.some(
      (t) => t?.from !== status || !Array.isArray(t.gates) || typeof t.satisfied !== "boolean",
    )
  ) {
    throw new Error("Inconsistent Flywheel gate response");
  }
  const passed = list.history.filter((row) => row.passed).length;
  const required = list.gated_transitions.filter((t) => t.gates.length);
  return {
    history: { passed, failed: list.history.length - passed },
    current: {
      gated_transitions: required.length,
      satisfied: required.filter((t) => t.satisfied).length,
    },
  };
}

export function feedback({ root, "bin-dir": bin = dirname(import.meta.dirname), log, issue }) {
  if (!root || !log || !issue) throw new Error("Choose --root, --log and --issue");
  const {
    roots: [source],
    pages: [page],
  } = projectPages({ root, binDir: bin, issueIds: [issue] });
  const status = page.status;
  if (!status) throw new Error("Missing Flywheel status");
  const project = createHash("sha256").update(source).digest("hex");
  const metrics = readMetrics(log, project, page.route);
  console.log(
    JSON.stringify({ issue, status, ...metrics, gates: gates(bin, source, issue, status) }),
  );
}

// One eligible first request per session and selected reference. A provider
// can also cache system text and tools. These counts cannot attribute a hit
// to an individual passage or prove which session populated the cache.
export function reuse({ root, route, log: logs = [] }) {
  if (!root || !route || logs.length < 2 || logs.length > 128) {
    throw new Error("Choose --root, --route and 2 to 128 session logs");
  }
  const project = createHash("sha256").update(realpathSync.native(root)).digest("hex");
  const ids = new Set();
  const groups = new Map();
  for (const log of logs) {
    const seen = new Set();
    for (const turn of readTurns(log, project)) {
      if (turn.route !== route || !turn.prefix) continue;
      if (ids.has(turn.id)) throw new Error("Duplicate session evidence");
      ids.add(turn.id);
      const { group, observed, input, cached } = turn.prefix;
      if (
        typeof group !== "string" ||
        !/^[a-f0-9]{64}$/.test(group) ||
        typeof observed !== "boolean" ||
        !Number.isSafeInteger(input) ||
        input < 0 ||
        !Number.isSafeInteger(cached) ||
        cached < 0 ||
        cached > input ||
        observed !== input > 0
      )
        invalid();
      if (seen.has(group)) continue;
      seen.add(group);
      const stats = groups.get(group) ?? {
        sessions: 0,
        failed: 0,
        missing_usage: 0,
        measured: 0,
        with_reads: 0,
        input_tokens: 0,
        cached_tokens: 0,
      };
      groups.set(group, stats);
      stats.sessions++;
      if (!turn.ok) {
        stats.failed++;
        continue;
      }
      if (!observed) {
        stats.missing_usage++;
        continue;
      }
      stats.measured++;
      if (cached) stats.with_reads++;
      stats.input_tokens += input;
      stats.cached_tokens += cached;
      if (!Number.isSafeInteger(stats.input_tokens)) invalid();
    }
    if (!seen.size) throw new Error("No project prefix samples for this route in a selected log");
  }
  return {
    logs: logs.length,
    groups: Array.from(groups.values(), (stats) => ({
      ...stats,
      cached_fraction: stats.input_tokens ? stats.cached_tokens / stats.input_tokens : null,
    })),
  };
}
