#!/usr/bin/env bash
set +x
set -euo pipefail

AUTH_ONLY=0
STEPS=6
if [[ "$#" -eq 1 && "$1" == --auth-only ]]; then
  AUTH_ONLY=1
  STEPS=3
elif [[ "$#" -ne 0 ]]; then
  echo "usage: $0 [--auth-only]" >&2
  exit 2
fi

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BASE="${HSM_CONSOLE_URL:-http://127.0.0.1:3847}"
BASE="${BASE%/}"
WEB_BASE="${HSM_COMPANY_CONSOLE_URL:-http://127.0.0.1:3050}"
WEB_BASE="${WEB_BASE%/}"
WEB_WAIT_SECS="${HSM_E2E_WEB_WAIT_SECS:-30}"
API_WAIT_SECS="${HSM_E2E_API_WAIT_SECS:-30}"
PROBE_TIMEOUT_SECS="${HSM_E2E_PROBE_TIMEOUT_SECS:-10}"
STREAM_TIMEOUT_SECS="${HSM_E2E_STREAM_TIMEOUT_SECS:-180}"
REPLY_TIMEOUT_SECS="${HSM_E2E_REPLY_TIMEOUT_SECS:-120}"
REPLY_RETRIES="${HSM_E2E_REPLY_RETRIES:-2}"
REPLY_RETRY_DELAY_SECS="${HSM_E2E_REPLY_RETRY_DELAY_SECS:-2}"
REPORT_PATH="${HSM_E2E_REPORT_PATH:-/tmp/agent-chat-endpoint-check.json}"
WEB_HEALTH_PATH="${HSM_E2E_WEB_HEALTH_PATH:-/workspace/start}"

# The API refuses unauthenticated company reads with 401, so the probe must
# present the local transport bearer the same way company-os-up.sh does: the
# explicit token, else the private bearer file under the auth home. The
# material travels through the environment, never through argv. Missing
# material leaves the probe unauthenticated so the 401 surfaces as the gate
# failure it is instead of being masked.
AUTH_HOME="${HSM_COMPANY_OS_AUTH_HOME:-${HSMII_HOME:-${HOME}/.hsmii}}"
API_BEARER_FILE="${HSM_COMPANY_API_BEARER_FILE:-$AUTH_HOME/company-os-api.bearer}"
API_BEARER="${HSM_COMPANY_API_BEARER_TOKEN:-}"
if [[ -z "$API_BEARER" && -r "$API_BEARER_FILE" ]]; then
  API_BEARER="$(tr -d '[:space:]' < "$API_BEARER_FILE")"
fi
export HSM_E2E_API_BEARER="$API_BEARER"

require_cmd() {
  if ! command -v "$1" >/dev/null 2>&1; then
    echo "error: required command '$1' not found" >&2
    exit 1
  fi
}

wait_for_url() {
  local url="$1"
  local max_secs="$2"
  local i
  for i in $(seq 1 "$max_secs"); do
    if curl -sfS -m "$PROBE_TIMEOUT_SECS" "$url" >/dev/null 2>&1; then
      return 0
    fi
    sleep 1
  done
  return 1
}

require_cmd curl
require_cmd python3

echo "[1/$STEPS] Verifying Company Console base URL..."
if ! wait_for_url "$WEB_BASE$WEB_HEALTH_PATH" "$WEB_WAIT_SECS"; then
  echo "error: Company Console is not live at $WEB_BASE" >&2
  echo "hint: start it with npm --prefix web/company-console run dev" >&2
  exit 1
fi
echo "ok: $WEB_BASE is reachable"

echo "[2/$STEPS] Verifying Company OS API health..."
if ! wait_for_url "$BASE/api/company/health" "$API_WAIT_SECS"; then
  echo "error: Company OS API is not healthy at $BASE/api/company/health" >&2
  echo "hint: start it with bash scripts/company-os-up.sh" >&2
  exit 1
fi
echo "ok: $BASE/api/company/health is reachable"

echo "[3/$STEPS] Verifying operator and company sessions..."
# Capture the credentials alongside the verified context, never on argv or
# in the report. A failed lookup must stop the script before either POST.
CONTEXT="$(BASE="$BASE" WEB_BASE="$WEB_BASE" AUTH_ONLY="$AUTH_ONLY" HSM_E2E_AUTH_HOME="$AUTH_HOME" HSM_E2E_ROOT="$ROOT" python3 - <<'PY'
import json, os, stat, sys, urllib.error, urllib.parse, urllib.request
base = os.environ["BASE"]
web = os.environ["WEB_BASE"]
auth_only = os.environ["AUTH_ONLY"] == "1"
bearer = os.environ.get("HSM_E2E_API_BEARER", "").strip()

def fail(message):
    print(f"error: {message}", file=sys.stderr)
    sys.exit(1)

# The transport bearer alone cannot list companies. Discover candidates
# from private bindings and verify each before using its tasks or model.
auth_home = os.environ.get("HSM_E2E_AUTH_HOME") or ""
root = os.environ.get("HSM_E2E_ROOT") or ""
tenant_dir = os.path.join(auth_home, "company-os-tenants")
local_binding = os.path.join(root, ".env.br-bv.local")
def binding_value(path, key):
    if os.path.islink(path):
        return ""
    try:
        with open(path) as handle:
            for line in handle:
                if line.startswith(key + "="):
                    return line.split("=", 1)[1].strip()
    except OSError:
        return ""
    return ""
def bound_companies():
    found = []
    local_company = binding_value(local_binding, "HSM_COMPANY_ID").lower()
    if local_company and binding_value(local_binding, "HSM_PRINCIPAL_TOKEN"):
        found.append(local_company)
    try:
        names = sorted(os.listdir(tenant_dir))
    except OSError:
        names = []
    for name in names:
        cid = name[: -len(".env")].lower() if name.endswith(".env") else ""
        if cid and cid not in found and binding_value(os.path.join(tenant_dir, name), "HSM_PRINCIPAL_TOKEN"):
            found.append(cid)
    return found
company_id = (os.environ.get("HSM_COMPANY_ID") or "").strip()
task_id = (os.environ.get("HSM_TASK_ID") or "").strip()
persona_pinned = bool((os.environ.get("HSM_PERSONA") or "").strip())
persona = (os.environ.get("HSM_PERSONA") or "operator").strip() or "operator"

def operator_token():
    explicit = os.environ.get("HSM_E2E_OPERATOR_TOKEN", "").strip()
    target = urllib.parse.urlsplit(web)
    if explicit or target.hostname not in ("127.0.0.1", "localhost", "::1"):
        return explicit
    for name in ("OPERATOR_SECRET", "HSM_OPERATOR_SECRET"):
        token = os.environ.get(name, "").strip()
        if token:
            return token
    path = os.path.join(auth_home, "company-os-operator.secret")
    try:
        mode = os.lstat(path).st_mode
        if not stat.S_ISREG(mode) or mode & 0o077:
            fail(f"expected a private operator secret file at {path}")
        with open(path) as handle:
            return handle.read().strip()
    except FileNotFoundError:
        return ""  # The Console decides whether local access needs a token.
    except OSError:
        fail(f"unable to read operator secret file at {path}")

def principal_token(cid):
    explicit = (os.environ.get("HSM_E2E_PRINCIPAL_TOKEN") or os.environ.get("HSM_PRINCIPAL_TOKEN") or "").strip()
    if explicit:
        return explicit
    token = binding_value(os.path.join(tenant_dir, cid + ".env"), "HSM_PRINCIPAL_TOKEN")
    if not token and binding_value(local_binding, "HSM_COMPANY_ID").lower() == cid.lower():
        token = binding_value(local_binding, "HSM_PRINCIPAL_TOKEN")
    return token

def get_json(origin, path, token, principal="", skip_stale=False):
    req = urllib.request.Request(origin + path)
    if token:
        req.add_unredirected_header("Authorization", f"Bearer {token}")
    if principal:
        req.add_unredirected_header("x-hsm-principal-token", principal)
    try:
        with urllib.request.urlopen(req, timeout=15) as r:
            return json.load(r)
    except urllib.error.HTTPError as e:
        if skip_stale and e.code == 401:
            try:
                reason = json.load(e)
            except ValueError:
                reason = None
            if isinstance(reason, dict) and reason.get("code") == "principal_token_invalid":
                return None
        fail(f"GET {path} returned HTTP {e.code}")
    except (OSError, ValueError) as e:
        fail(f"GET {path} failed ({type(e).__name__})")

def task_list(cid, principal):
    payload = get_json(base, f"/api/company/companies/{cid}/tasks", bearer, principal)
    if isinstance(payload, list):
        return payload
    return payload.get("tasks") or payload.get("items") or []

def active_model(cid, principal):
    payload = get_json(base, f"/api/company/companies/{cid}/models/active", bearer, principal)
    value = payload.get("active_model") if isinstance(payload, dict) else None
    return value.strip() if isinstance(value, str) else ""

# The model comes from whoever runs the gate, not from the company. Company OS
# is model- and harness-agnostic: HSM_E2E_HOST_MODEL is the harness's own
# attended selection and travels as a zeron_selected binding, so the probe
# never needs a company to have adopted anything and never adopts on its
# behalf. Only when the harness supplies no model does the probe fall back to
# the company's adopted model as an explicit Company-adopted fallback.
harness_model = (os.environ.get("HSM_E2E_HOST_MODEL") or "").strip()

# A pinned company is probed as given. Otherwise walk the bound companies in
# order and take the first one that has a task (and, only when the harness
# brought no model, an adopted model). The first company on a shared runtime
# is often an empty fixture.
candidates = [company_id] if company_id else bound_companies()
if not candidates:
    fail(
        f"no company principal binding found in {tenant_dir} or {local_binding}; "
        "the transport bearer cannot list companies (company_list_principal_required). "
        "Activate a company in Company Console, or set HSM_COMPANY_ID with HSM_E2E_PRINCIPAL_TOKEN"
    )
operator = operator_token()
session = get_json(web, "/api/operator-session", operator)
if not isinstance(session, dict) or session.get("authenticated") is not True:
    fail("Console operator session was not authenticated")

chosen_task = None
chosen_model = ""
authenticated = False
for cid in candidates:
    principal = principal_token(cid)
    if not principal:
        fail(f"no private principal binding is available for company {cid}")
    path = f"/api/company/companies/{cid}/work-packages/principal-session"
    session = get_json(base, path, bearer, principal, skip_stale=not company_id)
    if session is None:
        continue
    if not isinstance(session, dict) or session.get("company_id") != cid.lower():
        fail(f"principal session did not match company {cid}")
    authenticated = True
    if auth_only:
        break
    if task_id and company_id:
        chosen_model = harness_model or active_model(cid, principal)
        break
    tasks = task_list(cid, principal)
    if task_id:
        tasks = [task for task in tasks if task["id"] == task_id]
    if not tasks:
        continue
    model = harness_model or active_model(cid, principal)
    if model:
        chosen_task = tasks[0]
        chosen_model = model
        break
if not authenticated:
    fail("no valid company principal session (HTTP 401). Activate a company in Company Console")
if chosen_task is not None:
    task_id = chosen_task["id"]
    if not persona_pinned:
        persona = chosen_task.get("owner_persona") or persona
binding_source = "harness" if harness_model else "company"
print(cid, task_id, persona, chosen_model, binding_source, principal, operator, sep="\x1f")
PY
)"
# Non-whitespace IFS keeps empty fields (e.g. no task in auth-only mode).
IFS=$'\x1f' read -r COMPANY_ID TASK_ID PERSONA ACTIVE_MODEL BINDING_SOURCE HSM_E2E_PRINCIPAL_TOKEN HSM_E2E_OPERATOR_TOKEN <<< "$CONTEXT"
unset CONTEXT
if [[ "$AUTH_ONLY" == 1 ]]; then
  echo "ok: operator and principal sessions verified for company_id=$COMPANY_ID (read-only)"
  exit 0
fi
export HSM_E2E_PRINCIPAL_TOKEN HSM_E2E_OPERATOR_TOKEN

if [[ -z "${COMPANY_ID:-}" || -z "${TASK_ID:-}" || -z "${ACTIVE_MODEL:-}" ]]; then
  echo "error: unable to resolve company/task IDs for agent-chat probes" >&2
  echo "hint: if no error appears above, no bound company has a task and a model; set HSM_E2E_HOST_MODEL to the model this harness runs with, or probe a company that has adopted one" >&2
  exit 1
fi
echo "ok: company_id=$COMPANY_ID task_id=$TASK_ID persona=${PERSONA:-operator} model=$ACTIVE_MODEL binding=${BINDING_SOURCE:-company}"

echo "[4/6] Calling /api/agent-chat-reply with assertions..."
REPLY_JSON="$(python3 - "$WEB_BASE" "$COMPANY_ID" "$TASK_ID" "$PERSONA" "$ACTIVE_MODEL" "${BINDING_SOURCE:-company}" "$REPLY_TIMEOUT_SECS" "$REPLY_RETRIES" "$REPLY_RETRY_DELAY_SECS" <<'PY'
import json, os, socket, sys, time, urllib.request, uuid
from urllib.error import HTTPError, URLError
from urllib.parse import quote

web, company_id, task_id, persona, active_model, binding_source, timeout_s, retries_s, delay_s = sys.argv[1:10]
timeout_s = max(1, int(timeout_s))
retries = max(1, int(retries_s))
delay_s = max(0, int(delay_s))
model = active_model.strip()
lower = model.lower()
if "/" in model:
    provider = model.split("/", 1)[0].lower()
elif lower.endswith(":free") or ":cloud" in lower or lower.endswith("-cloud"):
    provider = "openrouter"
elif lower.startswith("gpt-") or lower.startswith("o1") or lower.startswith("o3"):
    provider = "openai"
elif lower.startswith("claude-"):
    provider = "anthropic"
elif lower.startswith("gemini-"):
    provider = "google"
else:
    provider = "ollama"
if binding_source == "harness":
    # The harness's own attended selection: the gate runs with whatever model
    # the operator's harness runs with, and Company OS records it as such.
    host_model_binding = {
        "schema": "hsm.company_os.host_model_binding.v1",
        "provider": provider,
        "model": model,
        "effective_model": model,
        "source": "zeron_selected",
        "attestation": {
            "authority": "zeron",
            "reference": "release-probe:HSM_E2E_HOST_MODEL",
        },
        "fallback_policy": "deny",
        "requested_model": None,
    }
else:
    host_model_binding = {
        "schema": "hsm.company_os.host_model_binding.v1",
        "provider": provider,
        "model": model,
        "effective_model": model,
        "source": "company_adopted_fallback",
        "attestation": {
            "authority": "company_os",
            "reference": f"company_active_model:{model}",
        },
        "fallback_policy": "company_adopted",
        "fallback_reason": "no attended host authority; parity-gated company fallback",
        "requested_model": None,
    }
body = {
    "taskId": task_id,
    "companyId": company_id,
    "persona": persona,
    "host_model_binding": host_model_binding,
    "notes": [{
        "at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "actor": "operator",
        "text": "Say hello in one sentence."
    }]
}
headers = {"Content-Type": "application/json"}
principal = os.environ.get("HSM_E2E_PRINCIPAL_TOKEN", "").strip()
if principal:
    headers["Cookie"] = (
        f"hsm_principal_token={quote(principal, safe='')}; "
        f"hsm_principal_company_id={quote(company_id, safe='')}"
    )
operator = os.environ.get("HSM_E2E_OPERATOR_TOKEN", "").strip()
if operator:
    headers["Authorization"] = f"Bearer {operator}"
last_err = None
for attempt in range(1, retries + 1):
    # Every attempt is its own billed turn: a fresh explicit Idempotency-Key
    # keeps a retry from colliding with the derived-key claim of the attempt
    # it replaces (that collision reads as 409 chat_turn_duplicate and hides
    # the error that caused the retry).
    req = urllib.request.Request(
        web + "/api/agent-chat-reply",
        data=json.dumps(body).encode(),
        headers={"Idempotency-Key": f"release-probe-{uuid.uuid4()}"},
        method="POST",
    )
    for name, value in headers.items():
        req.add_unredirected_header(name, value)
    try:
        with urllib.request.urlopen(req, timeout=timeout_s) as r:
            print(r.read().decode("utf-8", "replace"))
        break
    except HTTPError as e:
        detail = e.read().decode("utf-8", "replace")[:2000]
        print(f"error: /api/agent-chat-reply attempt {attempt}/{retries} returned HTTP {e.code}: {detail}", file=sys.stderr)
        last_err = e
        # A 4xx is a contract answer, not a transport fault; retrying it only masks it.
        if e.code < 500 or attempt >= retries:
            raise
        time.sleep(delay_s * attempt)
    except (socket.timeout, TimeoutError, URLError) as e:
        print(f"error: /api/agent-chat-reply attempt {attempt}/{retries} failed: {e}", file=sys.stderr)
        last_err = e
        if attempt >= retries:
            raise
        time.sleep(delay_s * attempt)
if last_err and retries <= 0:
    raise last_err
PY
)"

echo "[5/6] Calling /api/agent-chat-reply/stream with assertions..."
STREAM_OUT="$(python3 - "$WEB_BASE" "$COMPANY_ID" "$TASK_ID" "$PERSONA" "$ACTIVE_MODEL" "${BINDING_SOURCE:-company}" "$STREAM_TIMEOUT_SECS" <<'PY'
import json, os, sys, time, urllib.request
from urllib.parse import quote
web, company_id, task_id, persona, active_model, binding_source, timeout_s = sys.argv[1:8]
model = active_model.strip()
lower = model.lower()
if "/" in model:
    provider = model.split("/", 1)[0].lower()
elif lower.endswith(":free") or ":cloud" in lower or lower.endswith("-cloud"):
    provider = "openrouter"
elif lower.startswith("gpt-") or lower.startswith("o1") or lower.startswith("o3"):
    provider = "openai"
elif lower.startswith("claude-"):
    provider = "anthropic"
elif lower.startswith("gemini-"):
    provider = "google"
else:
    provider = "ollama"
if binding_source == "harness":
    host_model_binding = {
        "schema": "hsm.company_os.host_model_binding.v1",
        "provider": provider,
        "model": model,
        "effective_model": model,
        "source": "zeron_selected",
        "attestation": {
            "authority": "zeron",
            "reference": "release-probe:HSM_E2E_HOST_MODEL",
        },
        "fallback_policy": "deny",
        "requested_model": None,
    }
else:
    host_model_binding = {
        "schema": "hsm.company_os.host_model_binding.v1",
        "provider": provider,
        "model": model,
        "effective_model": model,
        "source": "company_adopted_fallback",
        "attestation": {
            "authority": "company_os",
            "reference": f"company_active_model:{model}",
        },
        "fallback_policy": "company_adopted",
        "fallback_reason": "no attended host authority; parity-gated company fallback",
        "requested_model": None,
    }
body = {
    "taskId": task_id,
    "companyId": company_id,
    "persona": persona,
    "host_model_binding": host_model_binding,
    "notes": [{
        "at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "actor": "operator",
        # The execution prompt routes to the native worker, which is
        # unattended by definition: the API pairs a worker run only with a
        # Company-adopted binding, because unattended execution spends model
        # authority that belongs to the company. A harness-supplied binding is attended
        # and executes through its own harness lane, so under it this step
        # proves the streaming lane conversationally and the report records
        # that the worker lane was not exercised.
        "text": (
            "run pwd and then explain what directory you are in"
            if binding_source == "company"
            else "Say hello in one sentence and name the persona you are speaking as."
        ),
    }]
}
headers = {"Content-Type": "application/json"}
principal = os.environ.get("HSM_E2E_PRINCIPAL_TOKEN", "").strip()
if principal:
    headers["Cookie"] = (
        f"hsm_principal_token={quote(principal, safe='')}; "
        f"hsm_principal_company_id={quote(company_id, safe='')}"
    )
operator = os.environ.get("HSM_E2E_OPERATOR_TOKEN", "").strip()
if operator:
    headers["Authorization"] = f"Bearer {operator}"
req = urllib.request.Request(
    web + "/api/agent-chat-reply/stream",
    data=json.dumps(body).encode(),
    method="POST",
)
for name, value in headers.items():
    req.add_unredirected_header(name, value)
with urllib.request.urlopen(req, timeout=int(timeout_s)) as r:
    print(r.read().decode("utf-8", "replace"))
PY
)"

echo "[6/6] Validating payloads and writing report..."
python3 - "$REPLY_JSON" "$STREAM_OUT" "$REPORT_PATH" "$BASE" "$WEB_BASE" "$COMPANY_ID" "$TASK_ID" "$PERSONA" "${BINDING_SOURCE:-company}" "$ACTIVE_MODEL" <<'PY'
import json, sys, time
reply_raw, stream_raw, report_path, base, web, company_id, task_id, persona, binding_source, active_model = sys.argv[1:11]
reply = json.loads(reply_raw)
events = []
for line in stream_raw.splitlines():
    line = line.strip()
    if not line:
        continue
    try:
        events.append(json.loads(line))
    except json.JSONDecodeError:
        pass

def non_empty_str(value):
    return isinstance(value, str) and bool(value.strip())

def classify_reply_payload(payload):
    if payload.get("ok") is not True:
        raise AssertionError("reply.ok must be true")
    outcome = payload.get("outcome")
    if outcome == "final_answer":
        assert non_empty_str(payload.get("reply")), "final_answer reply should include reply text"
        return outcome
    if outcome == "verified_worker_completion":
        assert non_empty_str(payload.get("run_id")), "verified worker completion requires run_id"
        assert payload.get("execution_verified") is True, "verified worker completion requires execution_verified=true"
        return outcome
    if outcome == "worker_handoff_pending":
        assert non_empty_str(payload.get("run_id")), "worker handoff requires run_id"
        assert payload.get("finalized") is False, "worker handoff must not be finalized"
        assert payload.get("execution_verified") is not True, "worker handoff must not be execution verified"
        return outcome
    if outcome == "worker_rejected_unverified":
        raise AssertionError("reply endpoint returned unverified worker rejection with ok=true")
    if non_empty_str(payload.get("reply")):
        return "direct_conversational"
    mode = payload.get("execution_mode")
    if mode in ("worker", "direct"):
        assert non_empty_str(payload.get("run_id")), "worker reply requires run_id"
        return "worker_dispatch"
    raise AssertionError("reply payload missing both conversational reply text and worker execution metadata")

def classify_done_event(done_event, all_events):
    assert done_event.get("ok") is True, "done.ok must be true"
    outcome = done_event.get("outcome")
    route = next((e for e in all_events if e.get("type") == "phase" and e.get("phase") == "turn_router"), None)
    route_worker = route.get("route_worker") if isinstance(route, dict) else None
    status = done_event.get("status")
    finalized = done_event.get("finalized")
    execution_mode = done_event.get("execution_mode")
    execution_verified = done_event.get("execution_verified")
    has_reply = non_empty_str(done_event.get("reply"))
    has_run_id = non_empty_str(done_event.get("run_id"))

    if outcome == "final_answer":
        assert has_reply, "final_answer done event should include reply text"
        return outcome
    if outcome == "verified_worker_completion":
        assert has_run_id, "verified worker completion requires run_id"
        assert execution_verified is True, "verified worker completion requires execution_verified=true"
        return outcome
    if outcome == "worker_handoff_pending":
        assert has_run_id, "worker handoff requires run_id"
        assert finalized is False or status == "running", "worker handoff should be running or not finalized"
        assert execution_verified is not True, "worker handoff must not be execution verified"
        return outcome
    if outcome == "worker_rejected_unverified":
        raise AssertionError("done event returned unverified worker rejection with ok=true")

    if route_worker is False:
        assert has_reply, "direct conversational done event should include reply text"
        return "direct_conversational"
    if execution_verified is True and execution_mode in ("worker", "direct"):
        return "verified_completion"
    if status == "running" and finalized is False and has_run_id:
        return "worker_handoff_running"
    if route_worker is True and has_run_id and execution_mode == "worker":
        return "worker_handoff_running"
    raise AssertionError("done event did not match any valid runtime outcome")

assert events, "stream produced no JSON events"
done = next((e for e in events if e.get("type") == "done"), None)
assert done is not None, "missing done event"
has_router = any(e.get("type") == "phase" and e.get("phase") == "turn_router" for e in events)
has_runtime = any(e.get("type") == "runtime" for e in events)
has_harness_meta = any(
    isinstance(e.get("harness_state"), str) or isinstance(e.get("interaction_kind"), str)
    for e in events
)
assert has_router, "missing turn_router phase event"
reply_outcome = classify_reply_payload(reply)
done_outcome = classify_done_event(done, events)
if done_outcome == "verified_completion":
    assert (has_runtime or has_harness_meta), "verified completion missing runtime/harness metadata events"
if done_outcome == "verified_worker_completion":
    assert (has_runtime or has_harness_meta), "verified completion missing runtime/harness metadata events"
report = {
    "ok": True,
    "checked_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
    "base": base,
    "web_base": web,
    "company_id": company_id,
    "task_id": task_id,
    "persona": persona,
    "host_model_binding": {
        "source": "zeron_selected" if binding_source == "harness" else "company_adopted_fallback",
        "supplied_by": binding_source,
        "model": active_model,
    },
    # Only a Company-adopted binding can drive the unattended native worker;
    # a harness binding proves the conversational and streaming lanes.
    "worker_lane_exercised": binding_source == "company",
    "reply": {
        "outcome": reply_outcome,
        "run_id": reply.get("run_id"),
        "execution_mode": reply.get("execution_mode"),
        "execution_verified": reply.get("execution_verified"),
        "status": reply.get("status"),
        "finalized": reply.get("finalized"),
        "worker_evidence": reply.get("worker_evidence"),
        "payload_outcome": reply.get("outcome"),
    },
    "stream": {
        "event_count": len(events),
        "has_turn_router": has_router,
        "has_runtime": has_runtime,
        "has_harness_meta": has_harness_meta,
        "done_outcome": done_outcome,
        "done_status": done.get("status"),
        "done_finalized": done.get("finalized"),
        "done_execution_mode": done.get("execution_mode"),
        "done_execution_verified": done.get("execution_verified"),
        "done_ok": done.get("ok"),
        "done_payload_outcome": done.get("outcome"),
    },
}
with open(report_path, "w", encoding="utf-8") as f:
    json.dump(report, f, indent=2, sort_keys=True)
print(f"ok: assertions passed; report={report_path}")
PY

echo "SUCCESS: agent-chat endpoint gate passed."
