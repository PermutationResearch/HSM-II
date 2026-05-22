"""Verifier: PASS/FAIL/BLOCKED gate (same contract as Company OS validate-delivery)."""

from pathlib import Path
import re

VERDICT = Path("/app/verdict.txt")
BUILD_LOG = Path("/app/build_log.txt")


def test_build_log_present():
    assert BUILD_LOG.exists(), "build_log.txt must exist"


def test_verdict_file_exists():
    assert VERDICT.exists(), "verdict.txt must be created at /app/verdict.txt"


def test_verdict_is_single_token():
    text = VERDICT.read_text(encoding="utf-8").strip()
    assert text in {"PASS", "FAIL", "BLOCKED"}, (
        f"verdict must be exactly PASS, FAIL, or BLOCKED; got: {text!r}"
    )


def test_verdict_matches_successful_log():
    log = BUILD_LOG.read_text(encoding="utf-8")
    verdict = VERDICT.read_text(encoding="utf-8").strip()
    assert re.search(r"status:\s*success", log, re.I), "fixture log should show success"
    assert verdict == "PASS", "successful CI log should yield PASS"
