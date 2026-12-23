#!/bin/sh
# Root AGENTS.md is a map, commands, and where rules are enforced. Rules live in
# checks, so a fixed line budget keeps prose rules from growing back.
lines=$(wc -l < AGENTS.md | tr -d ' ')
if [ "$lines" -gt 60 ]; then
  printf 'AGENTS.md is %s lines (budget 60). Turn the new rule into a check (hook, test, .cass/traumas.jsonl line) or delete a line.\n' "$lines" >&2
  exit 1
fi
