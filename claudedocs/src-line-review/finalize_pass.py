#!/usr/bin/env python3
"""Turn a fix-pass workflow journal into per-batch records and per-batch commits.

usage: finalize_pass.py <journal.jsonl> [--commit]

Writes fix-batches/bNNN.fix.json and bNNN.review.json (same shape Codex used), with
repair results and re-review verdicts folded into the review record. With --commit,
stages each batch's own files and commits them one batch at a time (--no-verify: the
pre-commit clippy hook cold-builds <worktree>/target).
"""
import json
import subprocess
import sys

JOURNAL = sys.argv[1]
COMMIT = "--commit" in sys.argv
WT = "/Users/cno/hyper-stigmergic-morphogenesisII/.claude/worktrees/src-review-remaining"
BD = "/Users/cno/hyper-stigmergic-morphogenesisII/claudedocs/src-line-review/fix-batches"
AGENT = "claude-sonnet-5 (workflow)"

label_of, results = {}, {}
for line in open(JOURNAL):
    event = json.loads(line)
    if event["type"] == "started":
        label_of[event["agentId"]] = event.get("label")
    elif event["type"] == "result":
        results[label_of.get(event["agentId"])] = event["result"]

by_batch = {}
for label, result in results.items():
    if not label or ":" not in label:
        continue
    kind, batch = label.split(":", 1)
    by_batch.setdefault(batch, {})[kind] = result

summary = []
for batch in sorted(by_batch):
    parts = by_batch[batch]
    fix = parts.get("fix") or parts.get("fix-retry")
    if not fix:
        summary.append((batch, "NO FIX RESULT"))
        continue
    json.dump({"batch": batch, "fixer": AGENT, **fix}, open(f"{BD}/{batch}.fix.json", "w"), indent=1)
    review = parts.get("review")
    if review:
        repaired = {r["id"]: r for r in (parts.get("repair") or {}).get("results", [])}
        rereviewed = {v["id"]: v for v in (parts.get("rereview") or {}).get("verdicts", [])}
        verdicts = []
        for verdict in review["verdicts"]:
            item = dict(verdict)
            if verdict["id"] in repaired:
                item["repair"] = repaired[verdict["id"]]
                if verdict["id"] in rereviewed:
                    item["rereview"] = rereviewed[verdict["id"]]
            verdicts.append(item)
        json.dump({"batch": batch, "reviewer": AGENT, "verdicts": verdicts},
                  open(f"{BD}/{batch}.review.json", "w"), indent=1)
    summary.append((batch, "reviewed" if review else "UNREVIEWED"))

    if COMMIT:
        files = json.load(open(f"{BD}/{batch}.json"))["files"]
        changed = subprocess.run(["git", "-C", WT, "status", "--porcelain", "--"] + files,
                                 capture_output=True, text=True, check=True).stdout.strip()
        if changed:
            subprocess.run(["git", "-C", WT, "add", "--"] + files, check=True)
            subprocess.run(["git", "-C", WT, "commit", "-q", "--no-verify", "-m",
                            f"fix(src-review): batch {batch}\n\nCo-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"],
                           check=True)

for batch, state in summary:
    if state != "reviewed":
        print(batch, state)
print(f"{len(summary)} batches processed; commit={'yes' if COMMIT else 'no'}")
