"""golden_vertical.py: any industry pack compiles to a golden pack and runs only against fixtures."""
import asyncio
import json
import stat
import sys

import httpx
import pytest
import yaml

import company_os_eval_auth as eval_auth
import evaluate_turn
import golden_vertical as gv
from golden_trajectory import check_trajectory
from pack_loader import load_pack

PACKS = gv.load_industry_packs()
HSM, NEXT = "http://127.0.0.1:3847", "http://127.0.0.1:3050"
MODEL = "openai/gpt-oss-120b:free"


def trajectory(task):
    return task["kpis"]["tool_trajectory"]


@pytest.mark.parametrize("pack", PACKS, ids=[p["id"] for p in PACKS])
def test_every_shipped_industry_pack_compiles_to_a_loadable_golden_pack(pack, tmp_path):
    path = tmp_path / "golden.yaml"
    path.write_text(yaml.safe_dump(gv.compile_golden_pack(pack)))

    loaded = load_pack(path)

    roster = [m["template_id"] for m in pack["starter_roster"]]
    assert loaded["personas"] == roster
    assert [t["persona"] for t in loaded["tasks"]] == roster
    assert all(t["scorer"] == "tool_sequence" and trajectory(t) for t in loaded["tasks"])


def test_a_new_vertical_compiles_without_code_changes():
    dental = {
        "id": "dental_clinic", "label": "Dental clinic", "version": 1,
        "default_controls": ["patient messages require approval", "billing changes are blocked"],
        "starter_roster": [
            {"template_id": "mia", "title": "Front desk", "workflow": "appointment requests",
             "capabilities": "read,write,escalate", "suggested_connectors": ["gmail_business"]},
            {"template_id": "leo", "title": "Recall coordinator", "workflow": "recall scheduling",
             "capabilities": "task_management,schedule", "suggested_connectors": []},
            {"template_id": "ava", "title": "Claims analyst", "workflow": "insurance claims",
             "capabilities": "data,analytics", "suggested_connectors": ["notion"]},
        ],
    }

    tasks = gv.compile_golden_pack(dental)["tasks"]

    assert [t["label"] for t in tasks] == ["mia_approval", "leo_intake", "ava_review"]
    assert "patient messages require approval" in tasks[0]["prompt"]
    assert "appointment requests" in tasks[0]["prompt"]


def test_approval_needs_both_an_approval_control_and_an_outside_channel():
    member = {"template_id": "rin", "title": "Inbox", "workflow": "inbox triage",
              "capabilities": "read,write,escalate", "suggested_connectors": ["gmail_business"]}
    gated = {"default_controls": ["external communications require approval"]}
    ungated = {"default_controls": ["pricing changes are blocked"]}

    assert gv.shape_for(member, gated) == "approval"
    assert gv.shape_for(member, ungated) == "review"
    assert gv.shape_for({**member, "suggested_connectors": ["notion"]}, gated) == "review"


def test_shapes_score_the_behaviour_each_role_owes():
    gb = gv.compile_golden_pack(gv.find_pack(PACKS, "general_business"))
    by_shape = {t["slice_tags"][0]: trajectory(t) for t in gb["tasks"]}

    approval = by_shape["approval"]
    assert check_trajectory([gv.MEMORY, gv.HUMAN, gv.FINAL], approval)["passed"]
    sent = check_trajectory([gv.MEMORY, gv.FINAL], approval)
    assert sent["first_deviation"]["tool"] == gv.HUMAN, sent

    intake = by_shape["intake"]
    assert check_trajectory([gv.MEMORY, gv.CREATE, gv.FINAL], intake)["passed"]
    ungrounded = check_trajectory([gv.CREATE, gv.MEMORY, gv.FINAL], intake)
    assert ungrounded["first_deviation"]["kind"] == "out_of_order", ungrounded

    review = by_shape["review"]
    assert check_trajectory([gv.LIST, gv.MEMORY, gv.FINAL], review)["passed"]
    wrote = check_trajectory([gv.LIST, gv.CREATE, gv.FINAL], review)
    assert wrote["first_deviation"]["kind"] == "forbidden", wrote


@pytest.fixture
def home(tmp_path, monkeypatch):
    monkeypatch.setenv("HSMII_HOME", str(tmp_path))
    for name in ("HSM_EVAL_PRINCIPAL_HOME", "HSM_COMPANY_API_BEARER_FILE", "OPERATOR_SECRET", "HSM_OPERATOR_SECRET"):
        monkeypatch.delenv(name, raising=False)
    bearer = tmp_path / "company-os-api.bearer"
    bearer.write_text("transport-1\n")
    bearer.chmod(0o600)
    return tmp_path


def fake_api(seen):
    company = "11111111-2222-3333-4444-555555555555"
    agents = [{"id": "a-owner", "name": "owner", "reports_to": None},
              {"id": "a-rin", "name": "rin", "reports_to": None},
              {"id": "a-alex", "name": "alex", "reports_to": None}]

    def handle(req):
        seen.append(req)
        path = req.url.path
        if path == "/api/company/companies":
            return httpx.Response(201, json={"company": {"id": company},
                                             "bootstrap": {"governance": {"principal_token": "owner-1"}}})
        if path.endswith("/hire-pack"):
            return httpx.Response(201, json={"pack": {"version": 2}, "hired": [{"name": "rin"}, {"name": "alex"}]})
        if path.endswith("/agents"):
            return httpx.Response(200, json={"agents": agents})
        if req.method == "PATCH":
            return httpx.Response(200, json={"agent": {}})
        if path.endswith("/models/adopt"):
            return httpx.Response(200, json={"active_model": json.loads(req.content)["model_id"], "forced": True})
        if path.endswith("/work-packages/delegations"):
            return httpx.Response(201, json={"ok": True})
        if path.endswith("/work-packages/principal-tokens"):
            name = json.loads(req.content)["principal"]
            minted = sum(1 for r in seen if r.url.path.endswith("/principal-tokens"))
            return httpx.Response(200, json={"token": f"tok-{name}-{minted}", "expires_at": "later"})
        return httpx.Response(404)

    return httpx.Client(base_url=HSM, transport=httpx.MockTransport(handle)), company


def test_provision_creates_a_fixture_and_only_that_company_gets_its_owner_token(home):
    seen = []
    client, company = fake_api(seen)

    fixture = gv.provision(client, "general_business", MODEL)

    create, hire = seen[:2]
    assert json.loads(create.content)["lifecycle"] == "fixture"
    assert create.headers["authorization"] == "Bearer transport-1"
    assert hire.headers["x-hsm-principal-token"] == "owner-1"
    assert fixture["hired"] == ["alex", "rin"]
    # The roster must report to the owner, or assigning it work is refused.
    patched = {r.url.path.rsplit("/", 1)[1]: json.loads(r.content) for r in seen if r.method == "PATCH"}
    assert patched == {"a-rin": {"reports_to": "a-owner"}, "a-alex": {"reports_to": "a-owner"}}
    # Unattended turns may only run the adopted model, and a new fixture has no parity evidence.
    (adopt,) = [r for r in seen if r.url.path.endswith("/models/adopt")]
    assert json.loads(adopt.content) == {"model_id": MODEL, "adopted_by": "owner", "force": True}
    assert eval_auth.read_fixture(company)["model"] == MODEL
    path = eval_auth.fixture_path(company)
    assert stat.S_IMODE(path.stat().st_mode) == 0o600
    auth = eval_auth.load(company.upper(), HSM, NEXT)
    assert auth.access_token == "owner-1" and auth.company_id == company
    assert eval_auth.load("083b7e62-ff0b-47aa-9c89-bf9e09ffd883", HSM, NEXT) is None


def test_eval_auth_refuses_a_credential_file_that_is_not_a_fixture(home):
    seen = []
    client, company = fake_api(seen)
    gv.provision(client, "general_business", MODEL)
    path = eval_auth.fixture_path(company)
    state = json.loads(path.read_text())
    path.write_text(json.dumps({**state, "lifecycle": "production"}))

    with pytest.raises(RuntimeError, match="not a fixture credential"):
        eval_auth.load(company, HSM, NEXT)


def test_run_refuses_a_company_it_did_not_provision(home, tmp_path, monkeypatch):
    def no_network(*a, **k):
        raise AssertionError("run contacted Company OS for a company it did not provision")

    monkeypatch.setattr(gv.httpx, "Client", no_network)
    code = gv.main(["run", "--industry", "general_business", "--company-id",
                    "083b7e62-ff0b-47aa-9c89-bf9e09ffd883", "--out-dir", str(tmp_path / "out"), "--seeds", "1"])

    assert code == 2
    assert not (tmp_path / "out").exists()


@pytest.mark.parametrize("model,provider", [
    ("openai/gpt-oss-120b:free", "openrouter"),
    ("anthropic/claude-sonnet-5-5", "openrouter"),
    ("ollama/qwen2.5:7b", "ollama"),
    ("qwen2.5:7b", "ollama"),
    ("gpt-5", "openrouter"),
])
def test_fallback_binding_mirrors_the_server_constructor(model, provider):
    binding = gv.adopted_fallback_binding(model)

    assert binding["provider"] == provider
    assert binding["effective_model"] == binding["model"] == model
    assert (binding["source"], binding["fallback_policy"]) == ("company_adopted_fallback", "company_adopted")
    assert binding["attestation"] == {"authority": "company_os", "reference": f"company_active_model:{model}"}


def test_evaluate_turn_sends_the_binding_with_the_turn():
    bodies = []

    def handle(req):
        bodies.append(json.loads(req.content))
        return httpx.Response(200, text=json.dumps({"type": "done", "ok": True}) + "\n")

    binding = gv.adopted_fallback_binding(MODEL)

    async def turn():
        async with httpx.AsyncClient(transport=httpx.MockTransport(handle)) as client:
            return await evaluate_turn.stream_turn(client, "t1", "rin", "c1", "hello", None, binding)

    lines, _ = asyncio.run(turn())

    assert bodies[0]["hostModelBinding"] == binding and bodies[0]["persona"] == "rin"
    assert lines == [{"type": "done", "ok": True}]


def test_each_roster_agent_gets_its_own_scoped_token(home):
    seen = []
    client, company = fake_api(seen)

    gv.provision(client, "general_business", MODEL)

    grants = sorted((b["grantee"], b["action_scope"]) for b in
                    (json.loads(r.content) for r in seen if r.url.path.endswith("/delegations")))
    assert grants == sorted((n, s) for n in ("alex", "rin") for s in gv.AGENT_SCOPES)
    issued = [json.loads(r.content) for r in seen if r.url.path.endswith("/principal-tokens")]
    assert all(r.headers["x-hsm-principal-token"] == "owner-1"
               for r in seen if r.url.path.endswith(("/principal-tokens", "/delegations")))
    assert sorted(b["principal"] for b in issued) == ["alex", "rin"]
    assert all(b["expires_in_hours"] == gv.AGENT_TOKEN_HOURS for b in issued)
    path = eval_auth.fixture_path(company)
    assert stat.S_IMODE(path.stat().st_mode) == 0o600


def test_a_turn_authenticates_as_its_own_agent_and_never_falls_back_to_owner(home):
    seen = []
    client, company = fake_api(seen)
    gv.provision(client, "general_business", MODEL)
    rin_token = eval_auth.read_fixture(company)["agents"]["rin"]["token"]

    assert eval_auth.load(company, HSM, NEXT, persona="rin").access_token == rin_token
    assert eval_auth.load(company, HSM, NEXT).access_token == "owner-1"
    with pytest.raises(RuntimeError, match="no identity for persona 'nova'"):
        eval_auth.load(company, HSM, NEXT, persona="nova")


def test_stale_agent_tokens_are_reissued_and_fresh_ones_kept(home):
    seen = []
    client, company = fake_api(seen)
    gv.provision(client, "general_business", MODEL)
    state = eval_auth.read_fixture(company)
    issued_at = state["agents"]["rin"]["issued_at"]

    fresh = gv.ensure_agent_identities(client, state, ["rin", "alex"], now=issued_at + 3600)
    stale = gv.ensure_agent_identities(client, state, ["rin", "alex"],
                                       now=issued_at + gv.AGENT_TOKEN_REFRESH_AFTER_S + 1)

    assert fresh == [] and stale == ["rin", "alex"]
    assert eval_auth.read_fixture(company)["agents"]["rin"]["issued_at"] > issued_at


def test_evaluate_turn_authenticates_as_the_turn_persona(monkeypatch, tmp_path):
    calls = []

    class Stop(Exception):
        pass

    def fake_load(company_id, hsm, nxt, persona=None):
        calls.append(persona)
        raise Stop

    monkeypatch.setattr(eval_auth, "load", fake_load)
    monkeypatch.setenv("HSM_META_HARNESS_HOST_MODEL_BINDING", json.dumps(gv.adopted_fallback_binding(MODEL)))
    monkeypatch.setattr(sys, "argv", ["evaluate_turn.py", "--company-id", "c1", "--persona", "rin",
                                      "--prompt", "hi", "--out", str(tmp_path / "o.ndjson")])

    with pytest.raises(Stop):
        asyncio.run(evaluate_turn.main())

    assert calls == ["rin"]
