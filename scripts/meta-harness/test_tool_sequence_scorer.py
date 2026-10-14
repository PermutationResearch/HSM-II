"""score_tool_sequence: existing check kinds and the partial-order golden trajectory.

Run: cd scripts/meta-harness && python3 -m pytest test_tool_sequence_scorer.py
"""
import asyncio

import httpx
import pytest

import kpi_verifier as kv
from pack_loader import load_pack

API = "http://company-os.test"
COMPANY = "0b1aeb33-4f4e-4c70-8d83-a66d087e24c5"

# Diamond: memory search and discovery in either order, then the task, then the answer.
DIAMOND = {
    "steps": [
        {"id": "memory", "tool": "company_memory_search"},
        {"id": "discover", "tool": "company_tool_discover"},
        {"id": "task", "tool": "company_create_task", "after": ["memory", "discover"]},
        {"id": "answer", "tool": "finalize_response", "after": ["task"]},
    ],
    "forbidden": ["company_update_task"],
}


def trace(*tools, params=None):
    """NDJSON shaped like a harness run: duplicate tool_start per call_id, then tool_complete."""
    lines = []
    for n, tool in enumerate(tools):
        start = {"event_type": "tool_start", "tool_name": tool, "call_id": f"call_{n}"}
        if params and n in params:
            start["tool_input"] = params[n]
        lines.append({"type": "runtime", "payload": start})
        lines.append({"type": "runtime_raw", "payload": dict(start)})
        lines.append({"type": "runtime", "payload": {"event_type": "tool_complete", "tool_name": tool, "call_id": f"call_{n}"}})
    lines.append({"type": "final_answer", "payload": {"message": "done"}})
    return lines


def score(kpis, lines, client=None):
    async def go():
        async with (client or httpx.AsyncClient(transport=httpx.MockTransport(_no_network))) as c:
            return await kv.score_tool_sequence(c, API, COMPANY, lines, kpis)
    kv.LAST_TRAJECTORY_REPORT = {}
    return asyncio.run(go())


def _no_network(request):
    raise AssertionError(f"scorer made an unexpected request: {request.url}")


def first_deviation():
    return kv.LAST_TRAJECTORY_REPORT["first_deviation"]


# ── Existing check kinds ──────────────────────────────────────────────────────

def test_contains_scores_fraction_of_required_tools_present():
    lines = trace("company_tool_discover", "finalize_response")
    got = score({"tool_sequence_contains": ["company_tool_discover", "company_tool_call"]}, lines)
    assert got == 0.5, f"one of two required tools present should score 0.5, got {got}"


def test_exact_requires_identical_order_and_counts_duplicate_starts_once():
    lines = trace("company_os_trace_query", "company_os_why")
    assert score({"tool_sequence_exact": ["company_os_trace_query", "company_os_why"]}, lines) == 1.0
    assert score({"tool_sequence_exact": ["company_os_why", "company_os_trace_query"]}, lines) == 0.0


def test_no_hallucinated_tool_key_scores_share_of_real_catalog_keys():
    def catalog(request):
        assert request.url.path == f"/api/company/companies/{COMPANY}/tools"
        return httpx.Response(200, json={"tools": [{"tool_key": "analytics.report"}]})

    lines = trace(
        "company_tool_call", "company_tool_call",
        params={0: {"tool_key": "analytics.report"}, 1: {"tool_key": "analytics.invented"}},
    )
    client = httpx.AsyncClient(transport=httpx.MockTransport(catalog))
    got = score({"no_hallucinated_tool_key": True}, lines, client=client)
    assert got == 0.5, f"one real and one invented tool_key should score 0.5, got {got}"


# ── Golden trajectory (partial order) ─────────────────────────────────────────

@pytest.mark.parametrize("order", [
    ("company_memory_search", "company_tool_discover"),
    ("company_tool_discover", "company_memory_search"),
])
def test_trajectory_accepts_every_order_the_dag_allows(order):
    lines = trace(*order, "company_create_task", "finalize_response")
    assert score({"tool_trajectory": DIAMOND}, lines) == 1.0, kv.LAST_TRAJECTORY_REPORT
    assert kv.LAST_TRAJECTORY_REPORT["matched"]["task"] == 2


def test_trajectory_allows_unlisted_and_repeated_calls():
    lines = trace(
        "company_tool_discover", "company_os_why", "company_memory_search",
        "company_memory_search", "company_create_task", "finalize_response",
    )
    assert score({"tool_trajectory": DIAMOND}, lines) == 1.0, kv.LAST_TRAJECTORY_REPORT


def test_trajectory_names_the_step_that_ran_before_its_predecessor():
    lines = trace("company_memory_search", "company_create_task", "company_tool_discover", "finalize_response")
    assert score({"tool_trajectory": DIAMOND}, lines) == 0.0
    dev = first_deviation()
    assert (dev["kind"], dev["step"], dev["index"]) == ("out_of_order", "task", 1), dev
    assert "'discover' (#2)" in dev["message"], dev["message"]
    assert len(kv.LAST_TRAJECTORY_REPORT["deviations"]) == 1, "a failed step must not cascade to its dependents"


def test_trajectory_reports_missing_required_step_at_end_of_trace():
    lines = trace("company_memory_search", "company_create_task", "finalize_response")
    assert score({"tool_trajectory": DIAMOND}, lines) == 0.0
    dev = first_deviation()
    assert (dev["kind"], dev["step"], dev["index"]) == ("missing", "discover", None), dev
    assert dev["message"].startswith("end of trace"), dev["message"]


def test_trajectory_forbidden_call_is_the_first_deviation_when_it_comes_first():
    lines = trace("company_update_task", "company_memory_search", "company_create_task", "finalize_response")
    assert score({"tool_trajectory": DIAMOND}, lines) == 0.0
    kinds = [d["kind"] for d in kv.LAST_TRAJECTORY_REPORT["deviations"]]
    assert kinds == ["forbidden", "missing"], kinds
    assert first_deviation()["index"] == 0


def test_trajectory_optional_step_may_be_skipped_but_not_misordered():
    spec = {
        "steps": [
            {"id": "query", "tool": "company_os_trace_query"},
            {"id": "memory", "tool": "company_memory_search", "optional": True, "after": ["query"]},
            {"id": "why", "tool": "company_os_why", "after": ["query", "memory"]},
        ],
    }
    assert score({"tool_trajectory": spec}, trace("company_os_trace_query", "company_os_why")) == 1.0
    assert score({"tool_trajectory": spec}, trace(
        "company_memory_search", "company_os_trace_query", "company_os_why",
    )) == 0.0
    dev = first_deviation()
    assert (dev["kind"], dev["step"], dev["index"]) == ("out_of_order", "memory", 0), dev


def test_trajectory_repeated_tool_steps_need_distinct_calls():
    spec = {
        "steps": [
            {"id": "first_call", "tool": "company_tool_call"},
            {"id": "second_call", "tool": "company_tool_call", "after": ["first_call"]},
        ],
    }
    assert score({"tool_trajectory": spec}, trace("company_tool_call", "company_tool_call")) == 1.0
    assert score({"tool_trajectory": spec}, trace("company_tool_call")) == 0.0
    assert first_deviation()["step"] == "second_call"


def test_trajectory_runs_alongside_existing_kinds_and_averages():
    lines = trace("company_memory_search", "company_create_task", "company_tool_discover", "finalize_response")
    kpis = {"tool_sequence_contains": ["company_create_task"], "tool_trajectory": DIAMOND}
    assert score(kpis, lines) == 0.5, "contains passes (1.0) and trajectory deviates (0.0)"


def test_composite_runs_tool_sequence_when_only_a_trajectory_is_declared():
    lines = trace("company_tool_discover", "company_memory_search", "company_create_task", "finalize_response")

    async def go():
        async with httpx.AsyncClient(transport=httpx.MockTransport(_no_network)) as c:
            return await kv.verify_kpis(c, API, COMPANY, 0.0, lines, "composite", {"tool_trajectory": DIAMOND})

    assert asyncio.run(go()) == 1.0
    assert [e["name"] for e in kv.LAST_SCORER_EVIDENCE] == ["tool_sequence"]
    assert kv.LAST_TRAJECTORY_REPORT["passed"] is True


@pytest.mark.parametrize("bad_spec, needle", [
    ({"steps": [{"id": "b", "tool": "x", "after": ["a"]}, {"id": "a", "tool": "y"}]}, "not an earlier step"),
    ({"steps": [{"tool": "x"}, {"tool": "x"}]}, "duplicate id 'x'"),
    ({"steps": [{"tool": "x"}], "forbidden": ["x"]}, "both a step and forbidden"),
    ({"steps": [{"tool": "x", "before": ["y"]}]}, "unknown keys: before"),
    ({"steps": []}, "non-empty list"),
])
def test_pack_loader_rejects_malformed_trajectory_with_the_task_label(tmp_path, bad_spec, needle):
    import yaml

    pack = {
        "company": {"id": COMPANY, "name": "Test"},
        "personas": ["qa-lead"],
        "tasks": [{
            "label": "golden_task", "persona": "qa-lead", "prompt": "p",
            "scorer": "tool_sequence", "kpis": {"tool_trajectory": bad_spec},
        }],
        "scoring": {"process_weight": 0.35, "kpi_weight": 0.65},
    }
    path = tmp_path / "pack.yaml"
    path.write_text(yaml.safe_dump(pack))
    with pytest.raises(ValueError) as err:
        load_pack(path)
    assert "golden_task" in str(err.value) and needle in str(err.value), str(err.value)
