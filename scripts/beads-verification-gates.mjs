#!/usr/bin/env node
// Verification evidence → br gate results (beads hsm-promotion-gates-as-br-gates-6vs
// and hsm-bv-drift-capacity-verification-9qx).
//
// br's gate engine is the queryable ledger for "is this bead closeable"; this
// script is the bridge that turns machine verification outputs into recorded
// gate results with evidence pointers, so promotion/review status lives in the
// ledger instead of prose notes.
//
// Subcommands:
//   record <bead> --gate <name> --status pass|fail --provider <p> --evidence <ptr> [--note <text>]
//       Record an externally produced result (test suite, review verdict).
//   drift <bead> [--agents N]
//       Run `bv -check-drift` against the committed baseline (.bv/baseline.json).
//       Exit 0 → pass; exit 2 (warnings) → pass with warning note; exit 1
//       (critical drift) → FAIL gate recorded.
//   capacity <bead> [--agents N]
//       Run `bv -robot-capacity` and record the projection (critical path,
//       parallelizable %, estimated days) as evidence. Fails only when bv
//       cannot produce a projection.
//   claim-check <bead> --as-of <gitref>
//       As-of anchored claim integrity: the bead's event history at <gitref>
//       must be a prefix of its current history. Extending history is normal;
//       rewriting recorded events is a claim-integrity failure.
//   transfer <epic> --plan <path> [--item-pattern <re>] [--levels 2,3]
//            [--exclude <re>] [--report-only] [--record]
//       Two-way plan-to-Beads audit (hsm-flywheel-guide-adoption-ydfh.1):
//       every plan item maps to a Bead under the epic, every Bead under the
//       epic anchors to a plan item (`Plan: <path>#<item>`) or declares
//       `Plan-addition: <reason>`, and no anchor names a removed item. Rules:
//       scripts/lib/plan-transfer.mjs. Read-only unless --record, which
//       reports gate `plan_transfer` on the epic. --report-only exits 0.
//
// record/drift/capacity/claim-check record their outcome via `br gate report`
// (pass AND fail are recorded — silence is not evidence). Exit codes: 0 gate
// passed, 1 gate failed (still recorded), 2 execution error (nothing recorded).

import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { dirname, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { citationToken, issueFromShow } from "./lib/bead-fingerprint.mjs";
import { auditTransfer, descendantsOf, extractPlanItems } from "./lib/plan-transfer.mjs";

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");

const ACTOR = process.env.BR_ACTOR || "verification-harness";
const MAX_NOTE = 900;

// HSM_BEAD_LEDGER_DIR selects another ledger (shared with bead-cite.mjs).
const LEDGER_DIR = process.env.HSM_BEAD_LEDGER_DIR?.trim()
  ? resolve(process.env.HSM_BEAD_LEDGER_DIR.trim())
  : REPO_ROOT;

function run(command, args) {
  // Run in the ledger directory so `br` opens this checkout's ledger whatever
  // directory the gate was invoked from.
  const result = spawnSync(command, args, {
    cwd: LEDGER_DIR,
    encoding: "utf8",
    timeout: 60_000,
    maxBuffer: 16 * 1024 * 1024,
  });
  return {
    status: result.status,
    stdout: (result.stdout ?? "").trim(),
    // br writes tracing lines (`<timestamp> DEBUG ...`) to stderr; keep only
    // the lines that explain a failure.
    stderr: (result.stderr ?? "")
      .split("\n")
      .filter((line) => !/^\S+Z\s+(TRACE|DEBUG|INFO)\s/.test(line))
      .join("\n")
      .trim(),
    error: result.error?.message ?? null,
  };
}

function parseJson(raw, label) {
  try {
    return JSON.parse(raw);
  } catch {
    throw new Error(`${label} did not return JSON: ${raw.slice(0, 200)}`);
  }
}

function flag(args, name) {
  const index = args.indexOf(name);
  return index >= 0 && index + 1 < args.length ? args[index + 1] : null;
}

// Every verdict names the Bead version it judged (`bead:<id>@<fingerprint>`),
// so `bead-cite.mjs check` can tell when the wording or acceptance criteria
// moved after the gate passed.
function citeBead(bead) {
  const shown = run("br", ["show", bead, "--json", "--no-auto-import", "--no-auto-flush"]);
  let issue = null;
  try {
    issue = issueFromShow(JSON.parse(shown.stdout));
  } catch {}
  if (shown.status !== 0 || issue?.id !== bead) {
    throw new Error(
      `cannot cite ${bead} for its gate record: ${shown.stderr || shown.stdout || shown.error}`,
    );
  }
  return citationToken(issue);
}

function reportGate({ bead, gate, provider, passed, note }) {
  const cited = `${citeBead(bead)} | ${note}`;
  const bounded = cited.length > MAX_NOTE ? `${cited.slice(0, MAX_NOTE)}…` : cited;
  const result = run(process.execPath, [
    resolve(REPO_ROOT, "scripts/br-governed.mjs"),
    "gate",
    "report",
    bead,
    ...(flag(process.argv.slice(2), "--to") ? ["--to", flag(process.argv.slice(2), "--to")] : []),
    "--gate",
    gate,
    "--provider",
    provider,
    "--status",
    passed ? "pass" : "fail",
    "--note",
    bounded,
    "--actor",
    ACTOR,
    "--json",
  ]);
  if (result.status !== 0) {
    let reason;
    try {
      const failure = JSON.parse(result.stdout).error;
      if (failure?.message) reason = `${failure.code ?? "br"}: ${failure.message}`;
    } catch {}
    reason ??=
      [result.stdout, result.stderr, result.error].filter(Boolean).join("\n") ||
      `exit ${result.status}`;
    throw new Error(`br gate report failed: ${reason}`);
  }
  return parseJson(result.stdout, "br gate report");
}

function emit(payload) {
  process.stdout.write(`${JSON.stringify(payload)}\n`);
}

function cmdRecord(bead, args) {
  const gate = flag(args, "--gate");
  const status = flag(args, "--status");
  const provider = flag(args, "--provider") ?? "external";
  const evidence = flag(args, "--evidence");
  const note = flag(args, "--note") ?? "";
  if (!gate || !["pass", "fail"].includes(status ?? "") || !evidence) {
    throw new Error("record requires --gate, --status pass|fail, and --evidence <pointer>");
  }
  const passed = status === "pass";
  const recorded = reportGate({
    bead,
    gate,
    provider,
    passed,
    note: `evidence: ${evidence}${note ? ` | ${note}` : ""}`,
  });
  emit({ subcommand: "record", bead, gate, passed, recorded });
  return passed ? 0 : 1;
}

function cmdDrift(bead) {
  const result = run("bv", ["-check-drift", "-robot-drift"]);
  if (result.status === null || result.status > 2 || result.error) {
    throw new Error(`bv -check-drift did not run: ${result.stderr || result.error}`);
  }
  const drift = parseJson(result.stdout, "bv -robot-drift");
  const baseline = drift.baseline ?? {};
  const summary = drift.summary ?? {};
  const passed = result.status !== 1;
  const recorded = reportGate({
    bead,
    gate: "bv_drift",
    provider: "bv:check-drift",
    passed,
    note:
      `evidence: baseline ${baseline.commit_sha ?? "?"} (${baseline.created_at ?? "?"})` +
      ` | critical=${summary.critical ?? "?"} warning=${summary.warning ?? "?"}` +
      (result.status === 2 ? " | non-critical drift present" : ""),
  });
  emit({ subcommand: "drift", bead, passed, exit_code: result.status, summary, recorded });
  return passed ? 0 : 1;
}

function cmdCapacity(bead, args) {
  const agents = flag(args, "--agents") ?? "2";
  const result = run("bv", ["-robot-capacity", "-agents", agents]);
  const passed = result.status === 0 && result.stdout.length > 0;
  if (!passed) {
    throw new Error(
      `bv -robot-capacity did not produce a projection: ${result.stderr || result.error}`,
    );
  }
  const capacity = parseJson(result.stdout, "bv -robot-capacity");
  const recorded = reportGate({
    bead,
    gate: "bv_capacity",
    provider: `bv:capacity:${agents}-agents`,
    passed: true,
    note:
      `evidence: ${capacity.open_issue_count ?? "?"} open, ` +
      `parallelizable ${Number(capacity.parallelizable_pct ?? 0).toFixed(1)}%, ` +
      `est ${Number(capacity.estimated_days ?? 0).toFixed(2)}d @ ${agents} agents, ` +
      `critical path: ${(capacity.critical_path ?? []).join(" -> ")}`,
  });
  emit({
    subcommand: "capacity",
    bead,
    agents: Number(agents),
    estimated_days: capacity.estimated_days,
    parallelizable_pct: capacity.parallelizable_pct,
    critical_path: capacity.critical_path,
    recorded,
  });
  return 0;
}

function beadEvents(beadId, asOf) {
  const args = ["-bead-history", beadId, "-format", "json"];
  if (asOf) args.unshift("-as-of", asOf);
  const result = run("bv", args);
  if (result.status !== 0) {
    throw new Error(
      `bv -bead-history failed${asOf ? ` at ${asOf}` : ""}: ${result.stderr || result.error}`,
    );
  }
  const history = parseJson(result.stdout, "bv -bead-history");
  const events = history.histories?.[beadId]?.events ?? [];
  return events.map((e) => `${e.event_type}@${e.timestamp}@${e.commit_sha ?? ""}`);
}

function cmdClaimCheck(bead, args) {
  const asOf = flag(args, "--as-of");
  if (!asOf) throw new Error("claim-check requires --as-of <gitref>");
  const past = beadEvents(bead, asOf);
  const current = beadEvents(bead, null);
  const rewritten = past.filter((event, index) => current[index] !== event);
  const passed = rewritten.length === 0;
  const recorded = reportGate({
    bead,
    gate: "bv_claim_integrity",
    provider: `bv:as-of:${asOf}`,
    passed,
    note: passed
      ? `evidence: ${past.length} events at ${asOf} are an exact prefix of ${current.length} current events`
      : `evidence: ${rewritten.length}/${past.length} recorded events at ${asOf} differ from current history — past claims were rewritten`,
  });
  emit({
    subcommand: "claim-check",
    bead,
    as_of: asOf,
    past_events: past.length,
    current_events: current.length,
    passed,
    recorded,
  });
  return passed ? 0 : 1;
}

function cmdTransfer(epic, args) {
  const planArg = flag(args, "--plan");
  if (!planArg) throw new Error("transfer requires --plan <path to the epic's plan markdown>");
  // Anchors are written repo-relative (`Plan: docs/plans/x.md#item`), so match
  // on the path relative to the repository root however --plan was spelled.
  const planPath = relative(REPO_ROOT, resolve(planArg));
  const itemPattern = flag(args, "--item-pattern");
  const levelsRaw = flag(args, "--levels");
  const levels = levelsRaw ? levelsRaw.split(",").map(Number) : undefined;
  if (levels && levels.some((level) => !Number.isInteger(level) || level < 1 || level > 6)) {
    throw new Error("--levels takes comma-separated heading levels 1-6");
  }
  let markdown;
  try {
    markdown = readFileSync(resolve(REPO_ROOT, planPath), "utf8");
  } catch (error) {
    throw new Error(`cannot read plan ${planPath}: ${error.message}`);
  }
  const items = extractPlanItems(markdown, {
    levels,
    itemPattern,
    exclude: flag(args, "--exclude"),
  });
  if (items.length === 0)
    throw new Error(`no plan items extracted from ${planPath}; check --levels or --item-pattern`);

  const cache = new Map();
  const lookup = (id) => {
    if (!cache.has(id)) {
      const shown = run("br", ["show", id, "--json"]);
      if (shown.status !== 0) {
        // `br show --json` reports a missing issue as a JSON error on stdout.
        let reason = shown.stderr || shown.error;
        try {
          reason = JSON.parse(shown.stdout).error?.message ?? reason;
        } catch {}
        throw new Error(`br show ${id} failed: ${reason ?? `exit ${shown.status}`}`);
      }
      const parsed = parseJson(shown.stdout, `br show ${id}`);
      cache.set(id, Array.isArray(parsed) ? parsed[0] : (parsed.issue ?? parsed));
    }
    return cache.get(id);
  };
  if (!lookup(epic)?.id) throw new Error(`epic ${epic} not found in the ledger`);
  const beads = descendantsOf(epic, lookup);

  const report = auditTransfer({ items, beads, planPath, itemPattern });
  let recorded = null;
  if (args.includes("--record")) {
    const c = report.counts;
    recorded = reportGate({
      bead: epic,
      gate: "plan_transfer",
      provider: `plan-transfer:${planPath}`,
      passed: report.passed,
      note:
        `evidence: ${c.plan_items} plan items, ${c.beads} beads; matched ${c.matched}, ` +
        `uncovered ${c.uncovered_items} [${report.uncovered_items.map((u) => u.item).join(", ")}], ` +
        `unanchored ${c.unanchored_beads} [${report.unanchored_beads.map((u) => u.bead).join(", ")}], ` +
        `dangling ${c.dangling_anchors}, additions ${c.additions}`,
    });
  }
  emit({
    subcommand: "transfer",
    epic,
    plan: planPath,
    item_pattern: itemPattern,
    ...report,
    recorded,
  });
  return report.passed || args.includes("--report-only") ? 0 : 1;
}

const [subcommand, bead, ...rest] = process.argv.slice(2);
try {
  if (!subcommand || !bead) {
    throw new Error(
      "usage: beads-verification-gates.mjs <record|drift|capacity|claim-check|transfer> <bead-id> [options]",
    );
  }
  const exit =
    subcommand === "record"
      ? cmdRecord(bead, rest)
      : subcommand === "drift"
        ? cmdDrift(bead)
        : subcommand === "capacity"
          ? cmdCapacity(bead, rest)
          : subcommand === "claim-check"
            ? cmdClaimCheck(bead, rest)
            : subcommand === "transfer"
              ? cmdTransfer(bead, rest)
              : (() => {
                  throw new Error(`unknown subcommand: ${subcommand}`);
                })();
  process.exit(exit);
} catch (error) {
  emit({ error: error instanceof Error ? error.message : String(error) });
  process.exit(2);
}
