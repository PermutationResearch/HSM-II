"""Render the four triage JSON files into a markdown appendix and print class counts."""
import json, os, sys, collections

here = os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')
parts = [
    ("AGENTS.md files", "triage-agents.json"),
    ("tasks/lessons.md lines 1-438", "triage-lessons-1.json"),
    ("tasks/lessons.md lines 439-924", "triage-lessons-2.json"),
    ("tasks/lessons.md lines 925-end", "triage-lessons-3.json"),
]
NAMES = {"A": "A diff/test", "B": "B command", "C": "C judgment", "D": "D not a rule"}


def cell(s):
    return str(s or "").replace("|", "\\|").replace("\n", " ").strip()


out, totals = [], collections.Counter()
for title, fn in parts:
    path = os.path.join(here, fn)
    if not os.path.exists(path):
        print(f"missing {fn}", file=sys.stderr)
        continue
    rows = json.load(open(path))
    counts = collections.Counter(r.get("class", "?") for r in rows)
    totals.update(counts)
    out.append(f"\n### {title} ({len(rows)} rules: " + ", ".join(f"{k} {counts[k]}" for k in "ABCD") + ")\n")
    out.append("| Source | Rule | Class | Existing enforcement | Proposal | FP risk | Delete prose after |")
    out.append("|---|---|---|---|---|---|---|")
    for r in rows:
        out.append("| " + " | ".join([
            cell(r.get("src")), cell(r.get("rule")), cell(r.get("class")), cell(r.get("existing")),
            cell(r.get("proposal")), cell(r.get("fp_risk")), "yes" if r.get("delete_prose_after") else "no",
        ]) + " |")
print("TOTALS", dict(totals), sum(totals.values()), file=sys.stderr)
open(os.path.join(here, "appendix.generated.md"), "w").write("\n".join(out) + "\n")
