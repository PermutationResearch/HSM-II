#!/usr/bin/env python3
"""Measure whether the skill list shows enough to pick the right skill.

  listing.py audit                    how many descriptions recent sessions had cut
  listing.py pack LIST SPLIT OUT      put a skill list and one split's messages in OUT
  listing.py grade SPLIT ANSWERS      score lines such as "t001: skill-name"

LIST holds one "- name: description" line per skill. SPLIT is tune, held, codex or email.
"""

import json
import random
import re
import sys
from pathlib import Path

PROMPTS = json.loads(Path(__file__).with_name("prompts.json").read_text())


def split_of(name):
    chosen = [p for p in PROMPTS if p["split"] == name]
    if not chosen:
        sys.exit(f"unknown split {name!r}: use tune, held, codex or email")
    return chosen


def audit():
    root = Path.home() / ".claude/projects"
    recent = sorted(root.glob("*/*.jsonl"), key=lambda p: p.stat().st_mtime)[-20:]
    for path in recent:
        text = None
        for line in path.open(errors="replace"):
            if "skill_listing" not in line:
                continue
            try:
                note = json.loads(line).get("attachment") or {}
            except json.JSONDecodeError:
                continue
            if note.get("type") == "skill_listing" and note.get("isInitial"):
                text = note.get("content", "")
        if text:
            skills = re.findall(r"^- (.+?): (.*)$", text, re.M)
            cut = sum(d.rstrip().endswith("…") for _, d in skills)
            print(
                f"{path.stem[:8]}  skills {len(skills)}  cut {cut}  characters {len(text)}"
            )


def pack(listing, split, out):
    messages = split_of(split)
    random.Random(7).shuffle(messages)
    body = "\n".join(f"{p['id']}: {p['text']}" for p in messages)
    Path(out).write_text(
        f"SKILLS\n{Path(listing).read_text().strip()}\n\nMESSAGES\n{body}\n"
    )


def grade(split, answers):
    given = dict(
        re.findall(r"([tce]\d+)\s*[:=]\s*`?([\w:.\-]+)", Path(answers).read_text())
    )
    prompts = split_of(split)
    right = 0
    for p in prompts:
        answer = given.get(p["id"], "MISSING")
        if answer in (p["gold"] or ["none"]):
            right += 1
        else:
            print(f"{p['id']}: wanted {p['gold'] or 'none'}, got {answer}")
    print(f"{right}/{len(prompts)} right")


COMMANDS = {"audit": (audit, 0), "pack": (pack, 3), "grade": (grade, 2)}

if __name__ == "__main__":
    command, *rest = sys.argv[1:] or [""]
    if command not in COMMANDS or len(rest) != COMMANDS[command][1]:
        sys.exit(__doc__)
    COMMANDS[command][0](*rest)
