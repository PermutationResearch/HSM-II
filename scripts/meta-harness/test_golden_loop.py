"""golden_loop.py: score live rollouts, propose one rule, A/B it, emit promotion inputs."""
import json
import subprocess
import sys
from pathlib import Path

import pytest
import yaml

import golden_loop
from harness_delta_filled import validate_filled_delta

HERE = Path(__file__).resolve().parent
DISCOVER, CALL, MEMORY, TASK, UPDATE = (
    "company_tool_discover", "company_tool_call", "company_memory_search",
    "company_create_task", "company_update_task",
)
RULE = f"Call {DISCOVER} before calling {CALL}."


@pytest.fixture
def pack(tmp_path):
    body = {
        "company": {"id": "00000000-0000-0000-0000-000000000000", "name": "Golden"},
        "personas": ["cto-agent"],
        "tasks": [
            {
                "label": "discover_then_call", "persona": "cto-agent", "prompt": "run a usage report",
                "scorer": "tool_sequence", "slice_tags": ["tool-use"],
                "kpis": {"tool_trajectory": {"steps": [
                    {"id": "discover", "tool": DISCOVER},
                    {"id": "call", "tool": CALL, "after": ["discover"]},
                ]}},
            },
            {
                "label": "ground_then_task", "persona": "cto-agent", "prompt": "create a checklist task",
                "scorer": "tool_sequence", "slice_tags": ["task-write"],
                "kpis": {"tool_trajectory": {
                    "steps": [
                        {"id": "memory", "tool": MEMORY},
                        {"id": "task", "tool": TASK, "after": ["memory"]},
                    ],
                    "forbidden": [UPDATE],
                }},
            },
        ],
    }
    path = tmp_path / "golden.yaml"
    path.write_text(yaml.safe_dump(body))
    return path


def write_rollout(out: Path, tools, finalized=True, error=False):
    out.parent.mkdir(parents=True, exist_ok=True)
    lines = [{"type": "meta", "run_id": f"run-{out.parent.name}-{out.stem}"}] + [
        {"type": "runtime", "payload": {"event_type": "tool_start", "tool_name": t, "call_id": f"c{i}"}}
        for i, t in enumerate(tools)
    ]
    if error:
        lines.append({"type": "error", "message": "worker LLM unavailable"})
    if finalized:
        lines.append({"type": "done", "ok": True, "finalized": True, "reply": "done"})
    out.write_text("".join(json.dumps(line) + "\n" for line in lines))


def agent(rule_fixes=True, rule_breaks_other=False):
    """A fake agent: calls before discovering unless a note carries the rule."""
    calls = []

    def run(task, notes, out):
        calls.append((task["label"], bool(notes)))
        ruled = any(RULE in n["text"] for n in notes)
        if task["label"] == "discover_then_call":
            fixed = ruled and rule_fixes
            write_rollout(out, [DISCOVER, CALL] if fixed else [CALL, DISCOVER])
        elif ruled and rule_breaks_other:
            write_rollout(out, [MEMORY, TASK, UPDATE])
        else:
            write_rollout(out, [MEMORY, TASK])

    run.calls = calls
    return run


def candidate_dir(out_dir):
    (found,) = [p for p in out_dir.iterdir() if p.name.startswith("golden-")]
    return found


def test_scores_conforming_deviating_and_invalid_rollouts(pack, tmp_path):
    arm = tmp_path / "arm"
    write_rollout(arm / "discover_then_call" / "seed0.ndjson", [DISCOVER, CALL])
    write_rollout(arm / "discover_then_call" / "seed1.ndjson", [CALL, DISCOVER])
    write_rollout(arm / "discover_then_call" / "seed2.ndjson", [], finalized=False, error=True)
    (arm / "discover_then_call" / "seed3.ndjson").write_text("")

    entry = golden_loop.scorecard(golden_loop.load_pack(pack), arm)["tasks"]["discover_then_call"]

    assert (entry["runs"], entry["valid"], entry["passed"]) == (4, 2, 1), entry
    by_name = {r["rollout"]: r for r in entry["rollouts"]}
    assert by_name["seed1.ndjson"]["first_deviation"]["kind"] == "out_of_order"
    assert by_name["seed2.ndjson"]["reason"] == "error before any tool call"
    assert by_name["seed3.ndjson"]["reason"] == "empty"


def test_proposes_rule_from_the_dag_edge_of_the_most_frequent_deviation(pack, tmp_path):
    arm = tmp_path / "arm"
    for seed in range(2):
        write_rollout(arm / "discover_then_call" / f"seed{seed}.ndjson", [CALL, DISCOVER])
    write_rollout(arm / "ground_then_task" / "seed0.ndjson", [MEMORY, TASK, UPDATE])
    loaded = golden_loop.load_pack(pack)
    card = golden_loop.scorecard(loaded, arm)

    proposal, skipped = golden_loop.propose(loaded, card)
    assert proposal["rule"] == RULE and proposal["count"] == 2 and skipped == [], proposal

    runner_up, skipped = golden_loop.propose(loaded, card, existing_text=RULE)
    assert runner_up["rule"] == f"For task-write requests, never call {UPDATE}.", runner_up
    assert skipped and "already says" in skipped[0], skipped


def test_never_proposes_a_tool_no_rollout_called(pack, tmp_path):
    # The agent never reaches memory search, so "start by calling it" names a tool
    # the surface under test may not expose; the out-of-order call is still fixable.
    arm = tmp_path / "arm"
    for seed in range(3):
        write_rollout(arm / "ground_then_task" / f"seed{seed}.ndjson", [TASK])
    write_rollout(arm / "discover_then_call" / "seed0.ndjson", [CALL, DISCOVER])
    loaded = golden_loop.load_pack(pack)

    proposal, skipped = golden_loop.propose(loaded, golden_loop.scorecard(loaded, arm))

    assert proposal["rule"] == RULE, proposal
    assert skipped == [f"ground_then_task/memory missing: no rollout ever called {MEMORY}"], skipped


def test_nothing_to_propose_when_every_discovery_run_conforms(pack, tmp_path):
    clean = tmp_path / "clean"
    write_rollout(clean / "discover_then_call" / "seed0.ndjson", [DISCOVER, CALL])
    write_rollout(clean / "ground_then_task" / "seed0.ndjson", [MEMORY, TASK])
    runner = agent()

    code = golden_loop.run_loop(pack, tmp_path / "run", runner, seeds=1, discovery_dir=clean)

    assert code == 2 and runner.calls == []


def test_accepted_candidate_feeds_promote_delta_unchanged(pack, tmp_path):
    baseline_policy = tmp_path / "active_policy.json"
    baseline_policy.write_text(json.dumps({"prompt_program": {
        "schema": "hsm.company_os.prompt_program.v1",
        "layers": [{"kind": "company", "version": "v1", "content": "Be precise."}],
    }}))
    out = tmp_path / "run"
    runner = agent()

    code = golden_loop.run_loop(pack, out, runner, seeds=3, baseline_policy=baseline_policy)

    cand = candidate_dir(out)
    verdict = json.loads((cand / "verdict.json").read_text())
    assert code == 0 and verdict["accepted"], verdict["checks"]
    assert verdict["rule"] == RULE and verdict["injection"] == "task_note"
    delta = json.loads((cand / "golden_delta.filled.json").read_text())
    assert validate_filled_delta(delta) == []
    assert delta["source_run_id"] == "run-discover_then_call-seed0", delta["source_run_id"]
    # discovery 3x2 runs without the note, then 3x2 interleaved baseline/candidate pairs
    assert runner.calls[6:8] == [("discover_then_call", False), ("discover_then_call", True)]

    proc = subprocess.run(
        [sys.executable, str(HERE / "company_os_promote_delta.py"), "--dry-run",
         "--filled-delta", str(cand / "golden_delta.filled.json"),
         "--policy-path", str(cand / "candidate_policy.json"),
         "--baseline-policy", str(cand / "baseline_policy.json"),
         "--before-metrics", str(cand / "before_metrics.json"),
         "--after-metrics", str(cand / "after_metrics.json")],
        capture_output=True, text=True,
    )
    assert proc.returncode == 0, proc.stdout + proc.stderr


def test_rejects_candidate_that_regresses_another_golden_task(pack, tmp_path):
    out = tmp_path / "run"
    code = golden_loop.run_loop(pack, out, agent(rule_breaks_other=True), seeds=3)

    verdict = json.loads((candidate_dir(out) / "verdict.json").read_text())
    assert code == 1 and not verdict["accepted"]
    assert verdict["checks"]["target_improves"]["ok"]
    assert not verdict["checks"]["no_regression"]["ok"], verdict["checks"]
    assert not (candidate_dir(out) / "candidate_policy.json").exists()


def test_rejects_candidate_that_does_not_move_the_target(pack, tmp_path):
    out = tmp_path / "run"
    code = golden_loop.run_loop(pack, out, agent(rule_fixes=False), seeds=3)

    verdict = json.loads((candidate_dir(out) / "verdict.json").read_text())
    assert code == 1 and not verdict["checks"]["target_improves"]["ok"], verdict["checks"]


def test_refuses_an_out_dir_holding_earlier_rollouts(pack, tmp_path):
    out = tmp_path / "run"
    write_rollout(out / "discovery" / "discover_then_call" / "seed9.ndjson", [CALL, DISCOVER])

    runner = agent()

    with pytest.raises(ValueError, match="not empty"):
        golden_loop.run_loop(pack, out, runner, seeds=1)
    assert runner.calls == []


def test_rejects_when_a_rollout_failed_to_run(pack, tmp_path):
    inner = agent()

    def flaky(task, notes, out):
        if notes and task["label"] == "ground_then_task" and out.name == "seed1.ndjson":
            return  # evaluate_turn crashed: no file
        inner(task, notes, out)

    out = tmp_path / "run"
    code = golden_loop.run_loop(pack, out, flaky, seeds=3)

    verdict = json.loads((candidate_dir(out) / "verdict.json").read_text())
    assert code == 1 and not verdict["checks"]["all_rollouts_valid"]["ok"], verdict["checks"]


def rule_blind(passes):
    """An agent that ignores notes; the target passes only on the (arm, seed) pairs in `passes`."""
    def run(task, notes, out):
        if task["label"] == "discover_then_call":
            lucky = (out.parent.parent.name, out.stem) in passes
            write_rollout(out, [DISCOVER, CALL] if lucky else [CALL, DISCOVER])
        else:
            write_rollout(out, [MEMORY, TASK])
    return run


def test_rejects_a_gain_inside_baseline_noise(pack, tmp_path):
    # The rule changes nothing. The candidate passes 2 of 3 by luck, and so does an
    # untouched baseline replica, so the candidate's gain is noise.
    lucky = {(arm, f"seed{s}") for arm in ("candidate", "baseline_replica") for s in (0, 1)}
    out = tmp_path / "run"
    code = golden_loop.run_loop(pack, out, rule_blind(lucky), seeds=3)

    verdict = json.loads((candidate_dir(out) / "verdict.json").read_text())
    assert code == 1 and not verdict["accepted"], verdict["checks"]
    assert verdict["checks"]["target_improves"]["ok"], "the gain over a single baseline is real but small"
    assert not verdict["checks"]["target_beats_noise"]["ok"], verdict["checks"]
    assert verdict["noise"]["target"] == {"baseline": 0, "replica": 2, "spread": 2}, verdict["noise"]


def test_rejects_candidate_that_regresses_under_a_second_model(pack, tmp_path):
    out = tmp_path / "run"
    code = golden_loop.run_loop(
        pack, out, agent(), seeds=3, cross_runner=agent(rule_breaks_other=True),
    )

    verdict = json.loads((candidate_dir(out) / "verdict.json").read_text())
    checks = verdict["checks"]
    assert code == 1 and not verdict["accepted"], checks
    assert all(checks[k]["ok"] for k in ("target_improves", "target_beats_noise", "no_regression")), checks
    assert not checks["cross_model_no_regression"]["ok"], checks
    assert checks["cross_model_no_regression"]["detail"] == ["ground_then_task: 3 -> 0"], checks
    assert not (candidate_dir(out) / "candidate_policy.json").exists()
