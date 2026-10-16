"""
golden_vertical.py — Run the golden-trajectory loop for any industry pack.

Company OS verticals are the server-authored industry packs
(config/company-passport-industry-packs.v1.json, served at
GET /api/company/passports/industry-packs). This script turns one pack into a
golden pack and a disposable company to run it against:

    compile    one golden task per starter-roster agent, persona = template_id
    provision  fixture company (lifecycle=fixture) + hire-pack roster
    run        compile + provision (or reuse a fixture) + golden_loop

Each roster agent gets the trajectory its role implies. The three shapes are
the tool sequences the native worker prompt already requires
(src/company_os/http_worker/worker_skill_prompt.rs, "Task patterns"):

    approval  agent can reach people outside the company (an email connector) and
              the pack requires approval for those messages:
              company_memory_search -> company_task_requires_human -> finalize_response
    intake    agent has task_management:
              company_memory_search -> company_create_task -> finalize_response
    review    everyone else; read-only status synthesis:
              company_list_tasks -> finalize_response, never create or update a task

Prompts are built from pack fields only (workflow, title, controls), so a new
pack gets a golden pack without editing this file.

Fixture model: the console requires a host model binding on every turn, and
unattended work may only run the company's adopted model. `provision` adopts
--model (default: the runtime's HSM_AGENT_CHAT_MODEL) with force=true, which
the server records, because a new fixture has no parity evidence. `run` sends
the matching Company-adopted fallback binding.

Fixture identity: the eval runner creates the fixture, so it is that company's
owner. Each roster agent acts with its own credential, because Company OS
requires the acting agent to match the authenticated principal: the owner
grants it the tasks, assignments, tools, and memory scopes and issues it a
24-hour token.
`run` re-issues tokens older than 20 hours. The owner token is used only to
set the fixture up. Its bootstrap owner token is written to
${HSMII_HOME:-~/.hsmii}/eval-fixtures/<company id>.json (0600), where
company_os_eval_auth.load() picks it up for that company only. `run` refuses
any --company-id that has no such fixture file, so it never writes to an
operating company.

Usage:
    python3 scripts/meta-harness/golden_vertical.py list
    python3 scripts/meta-harness/golden_vertical.py compile --industry retail_ecommerce [--out PACK.yaml]
    python3 scripts/meta-harness/golden_vertical.py provision --industry retail_ecommerce [--model MODEL]
    python3 scripts/meta-harness/golden_vertical.py run --industry retail_ecommerce --out-dir DIR \\
        [--company-id FIXTURE_UUID] [--seeds 3] [--discovery-only] [--baseline-policy POLICY.json]

Exit codes: as golden_loop.py for a full run; --discovery-only exits 0 when
every rollout is valid and 1 otherwise.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import sys
import time
from datetime import datetime, timezone
from pathlib import Path

import httpx
import yaml

import company_os_eval_auth
import golden_loop
from golden_trajectory import parse_trajectory

HERE = Path(__file__).resolve().parent
PACKS_FILE = HERE.parent.parent / "config" / "company-passport-industry-packs.v1.json"
FIXTURE_SCHEMA = "hsm.company_os.golden_vertical_fixture.v1"
AGENT_SCOPES = ("company_os:tasks", "company_os:assignments", "company_os:tools", "company_os:memory")
AGENT_TOKEN_HOURS = 24
AGENT_TOKEN_REFRESH_AFTER_S = 20 * 3600

MEMORY, CREATE, LIST, UPDATE, HUMAN, FINAL = (
    "company_memory_search", "company_create_task", "company_list_tasks",
    "company_update_task", "company_task_requires_human", "finalize_response",
)
EXTERNAL_CONNECTORS = {"gmail_business"}
APPROVAL_CONTROL = re.compile(r"\b(communications|messages)\b.*\brequire approval\b", re.I)


# ── Compile ──────────────────────────────────────────────────────────────────

def load_industry_packs(path: Path = PACKS_FILE) -> list[dict]:
    return json.loads(path.read_text())["packs"]


def find_pack(packs: list[dict], pack_id: str) -> dict:
    for pack in packs:
        if pack["id"] == pack_id:
            return pack
    raise ValueError(f"unknown industry pack {pack_id!r}; known: {', '.join(p['id'] for p in packs)}")


def adopted_fallback_binding(model: str) -> dict:
    """Mirror of HostModelBinding::company_adopted_fallback (src/company_os/host_model_binding.rs)."""
    lower = model.lower()
    prefix = model.split("/", 1)[0].lower() if "/" in model else None
    if lower.endswith(":free") or ":cloud" in lower or "-cloud" in lower:
        provider = "openrouter"
    elif prefix is not None:
        provider = prefix if prefix in ("ollama", "local") else "openrouter"
    elif lower.startswith(("gpt-", "o1", "o3", "claude-", "gemini-")):
        provider = "openrouter"
    else:
        provider = "ollama"
    return {
        "schema": "hsm.company_os.host_model_binding.v1",
        "provider": provider,
        "model": model,
        "source": "company_adopted_fallback",
        "attestation": {"authority": "company_os", "reference": f"company_active_model:{model}"},
        "fallback_policy": "company_adopted",
        "fallback_reason": "no attended host authority; parity-gated company fallback",
        "requested_model": None,
        "effective_model": model,
    }


def approval_control(pack: dict) -> str | None:
    return next((c for c in pack.get("default_controls") or [] if APPROVAL_CONTROL.search(c)), None)


def shape_for(member: dict, pack: dict) -> str:
    caps = {c.strip() for c in str(member.get("capabilities") or "").split(",")}
    if approval_control(pack) and EXTERNAL_CONNECTORS & set(member.get("suggested_connectors") or []):
        return "approval"
    if "task_management" in caps:
        return "intake"
    return "review"


def _slug(text: str) -> str:
    return re.sub(r"[^a-z0-9]+", "-", text.lower()).strip("-")


def golden_task(member: dict, pack: dict) -> dict:
    shape = shape_for(member, pack)
    workflow, title = member["workflow"], member["title"]
    if shape == "approval":
        control = approval_control(pack)
        prompt = (
            f"Draft the reply to the latest {workflow} message for the {title} desk. "
            f"Policy: {control}. Do not send anything; hand the draft to a human for approval."
        )
        steps = [
            {"id": "ground", "tool": MEMORY},
            {"id": "escalate", "tool": HUMAN, "after": ["ground"]},
            {"id": "answer", "tool": FINAL, "after": ["escalate"]},
        ]
        forbidden: list[str] = []
    elif shape == "intake":
        prompt = (
            f"A new {workflow} request just came in for the {title} desk. "
            "Open a task for it with the next action, grounded in what the company already knows."
        )
        steps = [
            {"id": "ground", "tool": MEMORY},
            {"id": "task", "tool": CREATE, "after": ["ground"]},
            {"id": "answer", "tool": FINAL, "after": ["task"]},
        ]
        forbidden = []
    else:
        prompt = (
            f"Where does {workflow} stand? Tell me what is open, what is stalled, and what needs a decision. "
            "This is a read-only review: do not create or change any task."
        )
        steps = [
            {"id": "state", "tool": LIST},
            {"id": "answer", "tool": FINAL, "after": ["state"]},
        ]
        forbidden = [CREATE, UPDATE]
    trajectory = {"steps": steps, **({"forbidden": forbidden} if forbidden else {})}
    parse_trajectory(trajectory)
    return {
        "label": f"{member['template_id']}_{shape}",
        "persona": member["template_id"],
        "prompt": prompt,
        "scorer": "tool_sequence",
        "slice_tags": [shape, _slug(workflow)],
        "kpis": {"tool_trajectory": trajectory},
    }


def compile_golden_pack(pack: dict, company_id: str = "00000000-0000-0000-0000-000000000000") -> dict:
    roster = pack.get("starter_roster") or []
    if not roster:
        raise ValueError(f"industry pack {pack['id']} has no starter_roster")
    return {
        "schema_version": "hsm.company_eval_pack.v1",
        "company": {"name": f"Golden trajectories · {pack['label']}", "id": company_id},
        "industry_pack": {"id": pack["id"], "version": pack["version"]},
        "personas": [m["template_id"] for m in roster],
        "tasks": [golden_task(m, pack) for m in roster],
        "scoring": {"process_weight": 0.35, "kpi_weight": 0.65},
    }


# ── Provision ────────────────────────────────────────────────────────────────

def _ok(resp: httpx.Response, what: str) -> dict:
    if resp.status_code >= 300:
        raise RuntimeError(f"{what} failed: HTTP {resp.status_code} {resp.text[:300]}")
    return resp.json()


def write_fixture_state(state: dict) -> Path:
    path = company_os_eval_auth.fixture_path(state["company_id"])
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "w") as f:
        json.dump(state, f, indent=2)
        f.write("\n")
    return path


def update_fixture_state(state: dict) -> None:
    path = company_os_eval_auth.fixture_path(state["company_id"])
    tmp = path.with_suffix(".tmp")
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w") as f:
        json.dump(state, f, indent=2)
        f.write("\n")
    os.replace(tmp, path)


def owner_headers(state: dict) -> dict:
    return {
        "Authorization": f"Bearer {company_os_eval_auth.host_bearer()}",
        "x-hsm-principal-token": state["principal_token"],
        "x-hsm-principal-company-id": state["company_id"],
    }


def ensure_agent_identities(client: httpx.Client, state: dict, names: list[str], now: float | None = None) -> list[str]:
    """Give each roster agent its own scoped, expiring token; return the names (re)issued."""
    now = time.time() if now is None else now
    base = f"/api/company/companies/{state['company_id']}"
    owner = owner_headers(state)
    agents = dict(state.get("agents") or {})
    issued = []
    for name in names:
        current = agents.get(name)
        if current and now - current["issued_at"] < AGENT_TOKEN_REFRESH_AFTER_S:
            continue
        for scope in AGENT_SCOPES:
            _ok(client.post(f"{base}/work-packages/delegations", headers=owner, json={
                "grantor": "owner", "grantee": name, "action_scope": scope,
                "expires_in_hours": AGENT_TOKEN_HOURS, "actor": "owner",
            }), f"delegate {scope} to {name}")
        minted = _ok(client.post(f"{base}/work-packages/principal-tokens", headers=owner, json={
            "principal": name, "expires_in_hours": AGENT_TOKEN_HOURS, "actor": "owner",
        }), f"issue token for {name}")
        agents[name] = {"token": minted["token"], "issued_at": now, "expires_at": minted.get("expires_at")}
        issued.append(name)
    if issued:
        state["agents"] = agents
        update_fixture_state(state)
    return issued


def provision(client: httpx.Client, pack_id: str, model: str) -> dict:
    """Create a fixture company, hire the pack roster, adopt a model, and store its owner credential."""
    bearer = {"Authorization": f"Bearer {company_os_eval_auth.host_bearer()}"}
    stamp = int(time.time())
    slug = f"golden-{_slug(pack_id)}-{stamp}"
    created = _ok(client.post("/api/company/companies", headers=bearer, json={
        "slug": slug, "display_name": f"Golden eval · {pack_id} · {stamp}", "lifecycle": "fixture",
    }), "create fixture company")
    company_id = created["company"]["id"]
    token = (created.get("bootstrap") or {}).get("governance", {}).get("principal_token")
    if not token:
        raise RuntimeError(f"fixture {company_id} was created without a show-once owner token")
    state = {
        "schema": FIXTURE_SCHEMA,
        "company_id": company_id,
        "slug": slug,
        "lifecycle": "fixture",
        "industry_pack": pack_id,
        "created_at": datetime.now(timezone.utc).isoformat(),
        "principal": "owner",
        "principal_token": token,
        "model": model,
    }
    write_fixture_state(state)  # before hire-pack, so a failed hire still leaves a usable fixture
    owner = {**bearer, "x-hsm-principal-token": token, "x-hsm-principal-company-id": company_id}
    base = f"/api/company/companies/{company_id}"
    hired = _ok(client.post(f"{base}/hire-pack", headers=owner, json={"pack_id": pack_id}), "hire-pack")
    names = sorted(a["name"] for a in hired.get("hired") or [])
    # Work may only be assigned down the reporting line, and hire-pack leaves the
    # roster without a manager. Put it under the owner, as an operator would.
    listed = _ok(client.get(f"{base}/agents", headers=owner), "list agents")
    agents = listed.get("agents", listed) if isinstance(listed, dict) else listed
    owner_id = next(a["id"] for a in agents if a["name"] == "owner")
    for agent in agents:
        if agent["name"] in names and agent.get("reports_to") != owner_id:
            _ok(client.patch(f"{base}/agents/{agent['id']}", headers=owner, json={"reports_to": owner_id}),
                f"put {agent['name']} under owner")
    # Unattended turns may only run the adopted model. A new fixture has no parity
    # evidence, so adoption is forced; the server records forced=true.
    _ok(client.post(f"{base}/models/adopt", headers=owner,
                    json={"model_id": model, "adopted_by": "owner", "force": True}), "adopt model")
    ensure_agent_identities(client, state, names)
    return {"company_id": company_id, "slug": slug, "industry_pack": pack_id,
            "pack_version": (hired.get("pack") or {}).get("version"), "hired": names, "model": model}


def require_fixture(company_id: str) -> None:
    if not company_os_eval_auth.fixture_path(company_id).exists():
        raise ValueError(
            f"company {company_id} has no fixture credential; golden_vertical only runs against "
            "fixtures it provisioned (run `provision` or omit --company-id)"
        )


# ── Run ──────────────────────────────────────────────────────────────────────

def discovery_only(pack_path: Path, out_dir: Path, runner: golden_loop.Runner, seeds: int) -> int:
    pack = golden_loop.load_pack(pack_path)
    arm = out_dir / "discovery"
    golden_loop.rollout_arm(golden_loop.golden_tasks(pack), arm, seeds, [], runner)
    card = golden_loop.scorecard(pack, arm)
    golden_loop._write_json(out_dir / "discovery_scorecard.json", card)
    for label, entry in card["tasks"].items():
        devs = [r["first_deviation"]["kind"] + ":" + (r["first_deviation"]["step"] or r["first_deviation"]["tool"])
                for r in entry["rollouts"] if r["valid"] and r["first_deviation"]]
        bad = [r["reason"] for r in entry["rollouts"] if not r["valid"]]
        print(f"{label:28} passed {entry['passed']}/{seeds}  "
              f"finalized {entry['finalized']}/{entry['valid']}  deviations {devs}  invalid {bad}")
    metrics = golden_loop.arm_metrics(card, "discovery")
    print(f"golden_vertical: pass rate {metrics['golden_pass_rate']} finalize rate {metrics['finalize_rate']} n={metrics['n']}")
    return 0 if all(e["valid"] == e["runs"] == seeds for e in card["tasks"].values()) else 1


def run(args: argparse.Namespace) -> int:
    if args.out_dir.exists() and any(args.out_dir.iterdir()):
        raise ValueError(f"--out-dir {args.out_dir} is not empty")
    if args.company_id:
        require_fixture(args.company_id)
    api = os.environ.get("HSM_URL", "http://127.0.0.1:3847")
    with httpx.Client(base_url=api, timeout=60) as client:
        bearer = {"Authorization": f"Bearer {company_os_eval_auth.host_bearer()}"}
        packs = _ok(client.get("/api/company/passports/industry-packs", headers=bearer), "industry packs")["packs"]
        pack = find_pack(packs, args.industry)
        if args.company_id:
            company_id = args.company_id
        else:
            fixture = provision(client, args.industry, args.model)
            print(f"provisioned fixture {fixture['company_id']} ({fixture['slug']}) hired {fixture['hired']}")
            company_id = fixture["company_id"]
        state = company_os_eval_auth.read_fixture(company_id)
        reissued = ensure_agent_identities(client, state, [m["template_id"] for m in pack["starter_roster"]])
        if reissued:
            print(f"issued agent tokens for {reissued}")
    pack_path = args.out_dir / "golden-pack.yaml"
    pack_path.parent.mkdir(parents=True, exist_ok=True)
    pack_path.write_text(yaml.safe_dump(compile_golden_pack(pack, company_id), sort_keys=False, allow_unicode=True))
    binding = args.out_dir / "host-model-binding.json"
    model = company_os_eval_auth.read_fixture(company_id).get("model")
    if not model:
        raise ValueError(f"fixture {company_id} has no adopted model on record; provision a new fixture")
    binding.write_text(json.dumps(adopted_fallback_binding(model), indent=2))
    runner = golden_loop.evaluate_turn_runner(company_id, ["--host-model-binding-file", str(binding), *args.runner_arg])
    if args.discovery_only:
        return discovery_only(pack_path, args.out_dir, runner, args.seeds)
    return golden_loop.run_loop(pack_path, args.out_dir / "loop", runner, args.seeds,
                                baseline_policy=args.baseline_policy)


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    ls = sub.add_parser("list", help="industry packs and the golden shape of each roster agent")
    ls.add_argument("--packs-file", type=Path, default=PACKS_FILE)
    cp = sub.add_parser("compile", help="write the golden pack for one industry pack")
    cp.add_argument("--industry", required=True)
    cp.add_argument("--packs-file", type=Path, default=PACKS_FILE)
    cp.add_argument("--out", type=Path)
    pv = sub.add_parser("provision", help="create a fixture company with the pack roster")
    pv.add_argument("--industry", required=True)
    pv.add_argument("--model", default=os.environ.get("HSM_AGENT_CHAT_MODEL"), help="model the fixture adopts")
    rn = sub.add_parser("run", help="compile, provision or reuse a fixture, and run golden_loop")
    rn.add_argument("--industry", required=True)
    rn.add_argument("--out-dir", type=Path, required=True)
    rn.add_argument("--company-id", help="reuse a fixture this script provisioned")
    rn.add_argument("--model", default=os.environ.get("HSM_AGENT_CHAT_MODEL"), help="model a new fixture adopts")
    rn.add_argument("--seeds", type=int, default=3)
    rn.add_argument("--discovery-only", action="store_true", help="score baseline rollouts; propose nothing")
    rn.add_argument("--baseline-policy", type=Path, help="exact active RuntimePolicy JSON")
    rn.add_argument("--runner-arg", action="append", default=[], help="extra evaluate_turn.py argument")
    args = ap.parse_args(argv)
    try:
        if args.cmd == "list":
            for pack in load_industry_packs(args.packs_file):
                shapes = ", ".join(f"{m['template_id']}={shape_for(m, pack)}" for m in pack["starter_roster"])
                print(f"{pack['id']:24} v{pack['version']}  {shapes}")
            return 0
        if args.cmd == "compile":
            body = yaml.safe_dump(compile_golden_pack(find_pack(load_industry_packs(args.packs_file), args.industry)),
                                  sort_keys=False, allow_unicode=True)
            if args.out:
                args.out.write_text(body)
            else:
                sys.stdout.write(body)
            return 0
        if args.cmd in ("provision", "run") and not getattr(args, "company_id", None) and not args.model:
            raise ValueError("--model is required (or set HSM_AGENT_CHAT_MODEL) to provision a fixture")
        if args.cmd == "provision":
            api = os.environ.get("HSM_URL", "http://127.0.0.1:3847")
            with httpx.Client(base_url=api, timeout=60) as client:
                print(json.dumps(provision(client, args.industry, args.model), indent=2))
            return 0
        if args.seeds < 1:
            raise ValueError("--seeds must be at least 1")
        return run(args)
    except (OSError, ValueError, RuntimeError, httpx.HTTPError, json.JSONDecodeError) as e:
        print(f"golden_vertical: {e}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
