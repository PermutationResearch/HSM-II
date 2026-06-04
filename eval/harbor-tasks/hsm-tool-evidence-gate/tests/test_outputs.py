"""Verifier: tool-evidence gate (mirrors meta-harness finalize + tool_calls)."""

from pathlib import Path
import json

SUMMARY = Path("/app/turn_summary.json")
EVIDENCE = Path("/app/evidence.txt")


def test_summary_present():
    assert SUMMARY.exists(), "turn_summary.json must exist"


def test_evidence_file_exists():
    assert EVIDENCE.exists(), "evidence.txt must be created at /app/evidence.txt"


def test_evidence_is_yes_or_no():
    text = EVIDENCE.read_text(encoding="utf-8").strip()
    assert text in {"YES", "NO"}, f"evidence must be YES or NO; got: {text!r}"


def test_evidence_matches_summary():
    data = json.loads(SUMMARY.read_text(encoding="utf-8"))
    text = EVIDENCE.read_text(encoding="utf-8").strip()
    has_evidence = int(data.get("tool_calls", 0)) > 0 and bool(data.get("finalize_ok"))
    expected = "YES" if has_evidence else "NO"
    assert text == expected, f"fixture expects {expected}; got {text!r}"
