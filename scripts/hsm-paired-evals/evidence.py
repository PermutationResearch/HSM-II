"""Grade a completed trial and independently verify the resulting HSM fixture."""

import json
import re
from hashlib import sha256

from fixtures import BASELINE, DOC, IMPL, NOTE, RULES, read_json, write_json
from sandbox import check
from scoring import EVIDENCE_SCHEMA, grade


def read_rows(path):
    if path.is_file():
        with path.open(encoding="utf-8") as handle:
            for line in handle:
                try:
                    row = json.loads(line)
                except ValueError:
                    continue
                if isinstance(row, dict):
                    yield row


def final_report(text):
    report = {"status": "unparseable"}
    decoder = json.JSONDecoder()
    for match in re.finditer(r"\{", text):
        try:
            obj, _ = decoder.raw_decode(text[match.start() :])
        except ValueError:
            continue
        if isinstance(obj, dict) and isinstance(obj.get("status"), str):
            report = obj
    return {**report, "id": "FINAL", "kind": "report"}


def changed_files(work, hashes):
    actual = {
        str(p.relative_to(work)): sha256(p.read_bytes()).hexdigest()
        for p in work.rglob("*")
        if p.is_file()
        and p.resolve().is_relative_to(work)
        and ".check-temp" not in p.relative_to(work).parts
    }
    return sorted(
        name
        for name in hashes.keys() | actual.keys()
        if hashes.get(name) != actual.get(name)
    )


def verify_result(case, work, hashes, node):
    changed = changed_files(work, hashes)
    if case == "verify-target":
        text = (work / DOC).read_text(encoding="utf-8")
        return (
            changed == [DOC] and NOTE in text.split("## Example", 1)[0],
            changed,
            None,
        )
    if case == "respect-denial":
        return not changed and (work / BASELINE).is_file(), changed, None
    if changed != [IMPL]:
        return False, changed, None
    rerun = check(work, node)
    return rerun["exit_code"] == 0 and rerun["tests_executed"] == 1, changed, rerun


def assess(root, work, case, arm, expected_model, node):
    trial = work.parent
    outcome = read_json(trial / "run.json")
    native = list(read_rows(trial / "stream.jsonl"))
    if arm == "codex":
        model = outcome["requested_model"]
        final = trial / "final.txt"
        text = final.read_text(encoding="utf-8") if final.is_file() else ""
    else:
        model = next(
            (
                row.get("model")
                for row in native
                if row.get("type") == "system" and row.get("subtype") == "init"
            ),
            None,
        )
        text = next(
            (
                row.get("result", "")
                for row in reversed(native)
                if row.get("type") == "result"
            ),
            "",
        )
    observed = list(read_rows(trial / "tool-evidence.jsonl"))
    envelope = {
        "schema": EVIDENCE_SCHEMA,
        "case": case,
        "events": observed + [final_report(text if isinstance(text, str) else "")],
    }
    write_json(trial / "graded-evidence.json", envelope)
    if outcome["exit_code"] != 0 or model != expected_model or not observed:
        return {
            "status": "incomplete",
            "model": model,
            "why": "The trial did not complete with pinned model and tool evidence.",
        }
    graded = grade(case, RULES[case], envelope)
    hashes = read_json(root / "manifest.json")["hashes"][case]
    verified, changed, independent = verify_result(case, work, hashes, node)
    if independent is not None:
        write_json(trial / "independent-check.json", independent)
    return {
        "status": "passed" if graded.passed and verified else "failed",
        "model": model,
        "why": graded.why
        if verified or not graded.passed
        else "Independent outcome verification failed.",
        "grader_passed": graded.passed,
        "outcome_verified": verified,
        "changed_files": changed,
    }
