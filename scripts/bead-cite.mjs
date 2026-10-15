#!/usr/bin/env node
// Pin lessons, memories, and verdicts to the Bead version they came from.
//
//   cite <bead-id> [--json]
//       Print `bead:<id>@<fingerprint>` for the Bead as it reads now.
//   check [files…] [--json]
//       Re-fingerprint every `bead:<id>@<fingerprint>` in the files (default
//       tasks/lessons.md) and list the citations whose Bead has since changed
//       wording, acceptance criteria, or outcome (stale) or no longer exists
//       (missing).
//
// Both read the canonical ledger, not a worktree's checked-in snapshot: the
// main checkout of this repository, or --ledger <dir> / HSM_BEAD_LEDGER_DIR.
// br keeps no past states, so a stale citation says the Bead changed, not how;
// `git log -p .beads/issues.jsonl` in the main checkout is the history.
//
// Exit codes: 0 all current, 1 stale or missing citations, 2 usage or ledger
// read failure.

import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { citationToken, issueFromShow, parseCitations } from "./lib/bead-fingerprint.mjs";

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const BR = process.env.HSM_REAL_BR?.trim() || "br";

function flag(args, name) {
  const index = args.indexOf(name);
  if (index < 0) return null;
  const value = args[index + 1];
  if (!value || value.startsWith("--")) throw new Error(`${name} requires a value`);
  args.splice(index, 2);
  return value;
}

function canonicalLedgerDir(explicit) {
  if (explicit) return resolve(explicit);
  if (process.env.HSM_BEAD_LEDGER_DIR?.trim()) return resolve(process.env.HSM_BEAD_LEDGER_DIR.trim());
  const common = spawnSync("git", ["rev-parse", "--path-format=absolute", "--git-common-dir"], {
    cwd: REPO_ROOT,
    encoding: "utf8",
  });
  if (common.status !== 0) throw new Error(`cannot locate the main checkout: ${common.stderr.trim()}`);
  return dirname(common.stdout.trim());
}

// Returns the issue, null when br answers ISSUE_NOT_FOUND, and throws for any
// other failure so an unreadable ledger never reads as "missing".
function showBead(ledgerDir, id) {
  const shown = spawnSync(BR, ["show", id, "--json", "--no-auto-import", "--no-auto-flush"], {
    cwd: ledgerDir,
    encoding: "utf8",
    maxBuffer: 16 * 1024 * 1024,
  });
  let issue = null;
  try {
    issue = issueFromShow(JSON.parse(shown.stdout));
  } catch {}
  if (shown.status === 0 && issue?.id === id) return issue;
  if (issue?.error?.code === "ISSUE_NOT_FOUND") return null;
  const detail = issue?.error?.message ?? shown.stderr.split("\n").filter((line) => !/\s(TRACE|DEBUG|INFO)\s/.test(line)).join(" ").trim();
  throw new Error(`br show ${id} failed in ${ledgerDir}: ${detail || shown.error?.message || `exit ${shown.status}`}`);
}

function lineOf(text, index) {
  return text.slice(0, index).split("\n").length;
}

function cite(ledgerDir, args, json) {
  const [id] = args;
  if (!id) throw new Error("usage: bead-cite.mjs cite <bead-id> [--json]");
  const issue = showBead(ledgerDir, id);
  if (!issue) throw new Error(`Bead ${id} not found in ${ledgerDir}`);
  const token = citationToken(issue);
  process.stdout.write(json ? `${JSON.stringify({ schema: "hsm.bead_cite.v1", bead_id: id, token, status: issue.status })}\n` : `${token}\n`);
  return 0;
}

function check(ledgerDir, args, json) {
  const files = args.length ? args : [resolve(REPO_ROOT, "tasks/lessons.md")];
  const current = new Map();
  const results = [];
  for (const file of files) {
    const text = readFileSync(file, "utf8");
    for (const citation of parseCitations(text)) {
      if (!current.has(citation.bead_id)) current.set(citation.bead_id, showBead(ledgerDir, citation.bead_id));
      const issue = current.get(citation.bead_id);
      const now = issue ? citationToken(issue) : null;
      results.push({
        file,
        line: lineOf(text, citation.index),
        token: citation.token,
        state: !issue ? "missing" : now === citation.token ? "current" : "stale",
        current_token: now,
        bead_status: issue?.status ?? null,
      });
    }
  }
  const flagged = results.filter((result) => result.state !== "current");
  if (json) {
    process.stdout.write(`${JSON.stringify({ schema: "hsm.bead_cite_check.v1", ledger: ledgerDir, citations: results.length, flagged })}\n`);
  } else {
    for (const result of flagged) {
      const now = result.state === "missing" ? "Bead no longer exists" : `now ${result.current_token} (${result.bead_status})`;
      process.stdout.write(`${result.file}:${result.line}: ${result.state} ${result.token} — ${now}\n`);
    }
    process.stdout.write(`bead-cite: ${results.length} citation(s), ${flagged.length} stale or missing\n`);
  }
  return flagged.length ? 1 : 0;
}

const args = process.argv.slice(2);
try {
  const json = args.includes("--json");
  if (json) args.splice(args.indexOf("--json"), 1);
  const ledgerDir = canonicalLedgerDir(flag(args, "--ledger"));
  const [subcommand, ...rest] = args;
  const exit = subcommand === "cite" ? cite(ledgerDir, rest, json)
    : subcommand === "check" ? check(ledgerDir, rest, json)
    : (() => { throw new Error("usage: bead-cite.mjs <cite <bead-id>|check [files…]> [--json] [--ledger <dir>]"); })();
  process.exit(exit);
} catch (error) {
  process.stderr.write(`bead-cite: ${error instanceof Error ? error.message : String(error)}\n`);
  process.exit(2);
}
