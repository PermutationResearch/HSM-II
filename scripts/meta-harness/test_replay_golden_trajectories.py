"""Offline golden-trajectory replay gate (scripts/check-before-push.sh)."""
import json

import pytest
import yaml

import replay_golden_trajectories as replay

SPEC = {
    "steps": [
        {"id": "discover", "tool": "company_tool_discover"},
        {"id": "call", "tool": "company_tool_call", "after": ["discover"]},
    ],
}


def write_recording(path, tools, expect=None):
    path.parent.mkdir(parents=True, exist_ok=True)
    lines = [{"type": "golden_expectation", "first_deviation": expect}] if expect else []
    lines += [
        {"type": "runtime", "payload": {"event_type": "tool_start", "tool_name": t, "call_id": f"c{n}"}}
        for n, t in enumerate(tools)
    ]
    path.write_text("".join(json.dumps(line) + "\n" for line in lines))


@pytest.fixture
def golden(tmp_path):
    pack = {
        "company": {"id": "00000000-0000-0000-0000-000000000000", "name": "Golden"},
        "personas": ["cto-agent"],
        "tasks": [{
            "label": "discover_then_call", "persona": "cto-agent", "prompt": "p",
            "scorer": "tool_sequence", "kpis": {"tool_trajectory": SPEC},
        }],
    }
    (tmp_path / "golden.yaml").write_text(yaml.safe_dump(pack))
    task_dir = tmp_path / "trajectories" / "golden" / "discover_then_call"
    write_recording(task_dir / "pass" / "ok.ndjson", ["company_tool_discover", "company_tool_call"])
    write_recording(
        task_dir / "reject" / "call-first.ndjson", ["company_tool_call", "company_tool_discover"],
        expect={"kind": "out_of_order", "step": "call", "index": 0},
    )
    return tmp_path, task_dir


def run(golden_dir, capsys):
    code = replay.main(["--golden-dir", str(golden_dir)])
    out = capsys.readouterr()
    return code, out.out + out.err


def test_repository_golden_recordings_replay_as_filed(capsys):
    code, output = run(replay.DEFAULT_GOLDEN_DIR, capsys)
    assert code == 0, output


def test_well_formed_golden_dir_passes(golden, capsys):
    code, output = run(golden[0], capsys)
    assert code == 0, output
    assert "rejected: #0 company_tool_call" in output, output


def test_deviating_pass_recording_fails_and_names_first_offending_step(golden, capsys):
    root, task_dir = golden
    write_recording(task_dir / "pass" / "drift.ndjson", ["company_tool_call", "company_tool_discover"])
    code, output = run(root, capsys)
    assert code == 1, output
    assert "pass/drift.ndjson: deviation: #0 company_tool_call: step 'call' must come after 'discover' (#1)" in output, output


def test_reject_recording_that_conforms_fails_the_gate(golden, capsys):
    root, task_dir = golden
    write_recording(
        task_dir / "reject" / "not-actually-bad.ndjson", ["company_tool_discover", "company_tool_call"],
        expect={"kind": "out_of_order"},
    )
    code, output = run(root, capsys)
    assert code == 1, output
    assert "but the recording conforms" in output, output


def test_reject_recording_must_deviate_for_the_filed_reason(golden, capsys):
    root, task_dir = golden
    write_recording(
        task_dir / "reject" / "wrong-reason.ndjson", ["company_tool_discover"],
        expect={"kind": "out_of_order", "step": "call"},
    )
    code, output = run(root, capsys)
    assert code == 1, output
    assert "expected first deviation {'kind': 'out_of_order', 'step': 'call'}, got {'kind': 'missing'" in output, output


def test_golden_task_without_pass_recordings_fails(golden, capsys):
    root, task_dir = golden
    (task_dir / "pass" / "ok.ndjson").unlink()
    code, output = run(root, capsys)
    assert code == 1, output
    assert "discover_then_call: no recordings in" in output, output


def test_recordings_for_unknown_task_fail(golden, capsys):
    root, _ = golden
    write_recording(root / "trajectories" / "golden" / "renamed_task" / "pass" / "a.ndjson", ["x"])
    code, output = run(root, capsys)
    assert code == 1, output
    assert "golden/renamed_task: recordings for a task with no tool_trajectory" in output, output
