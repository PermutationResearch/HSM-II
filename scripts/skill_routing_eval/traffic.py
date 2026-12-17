"""Routing on real traffic: which of your own messages should have loaded a
skill, and did the agent load it?

    python3 traffic.py extract --out runs/traffic.jsonl
    python3 traffic.py judge   --in runs/traffic.jsonl --out runs/traffic-judged.jsonl [--batch 12]
    python3 traffic.py score   --in runs/traffic-judged.jsonl

`extract` walks the local Claude Code transcripts. For each message you typed
(not tool results, reminders, compaction summaries or slash commands) it keeps
the skills the agent loaded in its response, and whether each target skill
was in that session's skill listing. Messages that mention a target's domain
are kept, plus a sample of the rest as negatives.

`judge` asks a model other than the one under test (Sonnet, no tools) which
target skill, if any, the message should have loaded, given the skills' own
descriptions. Its labels are a model's, not a person's; `score` says so.
"""

from __future__ import annotations

import argparse
import collections
import glob
import json
import os
import random
import re
import subprocess
from pathlib import Path

from common import USER_SKILLS, description_of

TARGETS = ["dataviz", "epicerie", "br-coordinate"]
DOMAIN = re.compile(
    r"chart|graph|plot|visuali|dashboard|heatmap|treemap|sparkline|diagram"
    r"|cook|grocer|épicerie|epicerie|souper|circulaire|flyer|panier|meal|recette|spéciaux|budget"
    r"|\bbeads?\b|\bbr\b|ready|blocked|stalled|standup|work on next|claim|swarm|ledger",
    re.I,
)
NOT_TYPED = ("<", "Caveat:", "This session is being continued", "[Request interrupted", "Base directory for this skill")


def typed_text(e: dict) -> str | None:
    """The text of a message the person typed, or None."""
    if e.get("type") != "user" or e.get("isMeta") or e.get("isCompactSummary"):
        return None
    content = e.get("message", {}).get("content")
    if isinstance(content, list):
        if any(isinstance(b, dict) and b.get("type") == "tool_result" for b in content):
            return None
        content = " ".join(b.get("text", "") for b in content if isinstance(b, dict) and b.get("type") == "text")
    if not isinstance(content, str):
        return None
    text = content.strip()
    if not text or text.startswith(NOT_TYPED) or text.startswith("/"):
        return None
    return text


def created() -> dict[str, str]:
    """When each of your own target skills was created (ISO, UTC). Sessions
    from before the listing was recorded (2026-10-14) count from then on;
    dataviz is built in, with no date to go by, so only recorded listings
    count for it."""
    from datetime import datetime, timezone
    out = {}
    for t in TARGETS:
        d = USER_SKILLS / t
        if t != "dataviz" and d.is_dir():
            st = os.stat(d)
            born = getattr(st, "st_birthtime", st.st_mtime)
            out[t] = datetime.fromtimestamp(born, timezone.utc).strftime("%Y-%m-%dT%H:%M:%S")
    return out


def extract(args: argparse.Namespace) -> None:
    files = sorted(glob.glob(os.path.expanduser("~/.claude/projects/*/*.jsonl")))
    since = created()
    print("eligible from:", since)
    rows: list[dict] = []
    for f in files:
        listed: set[str] = set()
        current: dict | None = None
        try:
            lines = open(f, errors="ignore").read().splitlines()
        except OSError:
            continue
        for line in lines:
            try:
                e = json.loads(line)
            except json.JSONDecodeError:
                continue
            for sk in TARGETS:
                if sk not in listed and (f"- {sk}:" in line or f"\\n- {sk}" in line):
                    listed.add(sk)
            text = typed_text(e)
            if text is not None:
                if current:
                    rows.append(current)
                at = e.get("timestamp") or ""
                eligible = set(listed) | {t for t, d in since.items() if at >= d}
                current = {"session": Path(f).stem, "at": at, "text": text[:1200],
                           "listed": sorted(eligible), "loaded": [], "first_tool": None}
                continue
            if current and e.get("type") == "assistant":
                for b in e.get("message", {}).get("content", []) or []:
                    if b.get("type") == "tool_use":
                        if current["first_tool"] is None:
                            current["first_tool"] = b.get("name")
                        if b.get("name") == "Skill":
                            current["loaded"].append((b.get("input") or {}).get("skill"))
        if current:
            rows.append(current)
    rows = [r for r in rows if r["listed"]]
    # Resumed and forked sessions copy earlier messages into new transcripts:
    # keep each message once (the copy whose response loaded the most).
    unique: dict[tuple[str, str], dict] = {}
    for r in rows:
        key = (r["text"], (r["at"] or "")[:19])
        if key not in unique or len(r["loaded"]) > len(unique[key]["loaded"]):
            unique[key] = r
    rows = list(unique.values())
    hits = [r for r in rows if DOMAIN.search(r["text"]) or set(r["loaded"]) & set(TARGETS)]
    rest = [r for r in rows if r not in hits]
    random.Random(7).shuffle(rest)
    keep = hits + rest[: args.negatives]
    with open(args.out, "w") as out:
        for i, r in enumerate(keep):
            out.write(json.dumps({"id": f"t{i:04d}", "domain_hit": r in hits} | r, ensure_ascii=False) + "\n")
    print(f"{len(rows)} typed messages with a target listed; kept {len(hits)} domain hits + {min(len(rest), args.negatives)} others")


JUDGE = """You label routing data. Below are skills an AI coding assistant could load, then numbered messages a person typed to the assistant.

Skills:
{skills}

For each message, say which ONE skill the assistant should have loaded before answering, or "none". A skill should load only when the message asks for that skill's job; mentioning a word from its domain is not enough. Judge only from the message.

Messages:
{messages}

Answer with JSON only, one object per message, in order: [{{"n": 1, "skill": "dataviz" | "epicerie" | "br-coordinate" | "flywheel-review" | "none", "why": "a few words"}}, ...]"""

# Competitors the judge must know, so a message that another skill serves
# better is not counted against a target.
COMPETITORS = ["flywheel-review"]


def judge(args: argparse.Namespace) -> None:
    rows = [json.loads(l) for l in Path(args.inp).read_text().splitlines() if l.strip()]
    skills = "\n".join(f"- {t}: {description_of(t) if t != 'dataviz' else DATAVIZ}" for t in TARGETS + COMPETITORS)
    out = []
    for start in range(0, len(rows), args.batch):
        batch = rows[start:start + args.batch]
        messages = "\n\n".join(f"{i + 1}. {r['text'][:900]}" for i, r in enumerate(batch))
        prompt = JUDGE.format(skills=skills, messages=messages)
        done = subprocess.run(
            ["claude", "-p", prompt, "--model", args.model, "--tools", "", "--output-format", "json",
             "--no-session-persistence", "--setting-sources", "project", "--strict-mcp-config", "--disable-slash-commands"],
            cwd=Path(args.inp).parent, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=600)
        answer = json.loads(done.stdout).get("result", "") if done.stdout.strip() else ""
        m = re.search(r"\[.*\]", answer, re.S)
        labels = json.loads(m.group(0)) if m else []
        by_n = {x.get("n"): x for x in labels if isinstance(x, dict)}
        for i, r in enumerate(batch):
            lab = by_n.get(i + 1, {})
            out.append(r | {"judge": lab.get("skill"), "judge_why": lab.get("why"), "judge_model": args.model})
        print(f"  {min(start + args.batch, len(rows))}/{len(rows)}")
    with open(args.out, "w") as f:
        for r in out:
            f.write(json.dumps(r, ensure_ascii=False) + "\n")


# dataviz is built into Claude Code; its description as the listing shows it.
DATAVIZ = ("Use this skill whenever you are about to create ANY chart, graph, plot, dashboard, or data "
           "visualization, in ANY output medium - an HTML or React artifact, inline SVG, plotting code in any "
           "library, an image/PNG you will render and upload, or a chart shared into Slack.")


def score(args: argparse.Namespace) -> None:
    rows = [json.loads(l) for l in Path(args.inp).read_text().splitlines() if l.strip()]
    if args.unique:
        # Copies of one message across resumed transcripts carry different
        # timestamps; count each text once, keeping a copy that loaded.
        by_text: dict[str, dict] = {}
        for r in rows:
            if r["text"] not in by_text or len(r["loaded"]) > len(by_text[r["text"]]["loaded"]):
                by_text[r["text"]] = r
        rows = list(by_text.values())
    print(f"{len(rows)} messages judged by {rows[0].get('judge_model') if rows else '?'} (model labels, not a person's)")
    for t in TARGETS:
        eligible = [r for r in rows if t in r["listed"]]
        pos = [r for r in eligible if r.get("judge") == t]
        hit = [r for r in pos if t in r["loaded"]]
        fp = [r for r in eligible if t in r["loaded"] and r.get("judge") != t]
        other = collections.Counter(s for r in pos if t not in r["loaded"] for s in r["loaded"])
        print(f"{t:14s} should load: {len(pos):3d}  loaded: {len(hit):3d}  recall {len(hit) / len(pos) if pos else float('nan'):.2f}"
              f"  loaded without the judge's label: {len(fp)}  misses that loaded another skill: {dict(other)}")
        if args.examples:
            for r in pos:
                if t not in r["loaded"]:
                    print(f"    miss ({r['first_tool']}): {r['text'][:110]!r}")


def main() -> None:
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    e = sub.add_parser("extract")
    e.add_argument("--out", required=True)
    e.add_argument("--negatives", type=int, default=60)
    j = sub.add_parser("judge")
    j.add_argument("--in", dest="inp", required=True)
    j.add_argument("--out", required=True)
    j.add_argument("--model", default="sonnet")
    j.add_argument("--batch", type=int, default=12)
    s = sub.add_parser("score")
    s.add_argument("--in", dest="inp", required=True)
    s.add_argument("--examples", action="store_true")
    s.add_argument("--unique", action="store_true", help="count each distinct message text once")
    a = ap.parse_args()
    {"extract": extract, "judge": judge, "score": score}[a.cmd](a)


if __name__ == "__main__":
    main()
