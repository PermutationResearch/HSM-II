#!/usr/bin/env python3
"""Exercise installed harnesses through the real governed broker; never mint grants.

Without --execute this reads CLI metadata and writes a blocked readiness report.
Execution requires private server-issued admissions and Company OS ledger readback.
No credential bytes, prompts, model output, or raw diagnostics are persisted.
"""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import queue
import re
import shutil
import signal
import stat
import subprocess
import threading
import time
from datetime import datetime, timezone
from urllib.request import HTTPRedirectHandler, Request, build_opener
from urllib.parse import urlparse
from ipaddress import ip_address
from urllib.error import HTTPError

ROOT = Path(__file__).resolve().parent.parent
HARNESSES = {"codex": "codex", "claude-code": "claude", "pi": "pi", "omp": "omp"}
SCENARIOS = ("normal", "cancel", "timeout", "crash", "provider_failure", "approval_continuation")


def sha(data):
    return hashlib.sha256(data).hexdigest()


def private_json(path):
    path = Path(path)
    metadata = path.lstat()
    if not stat.S_ISREG(metadata.st_mode) or stat.S_IMODE(metadata.st_mode) & 0o077:
        raise ValueError("admission must be a private regular file")
    if metadata.st_uid != os.getuid() or metadata.st_size > 262144:
        raise ValueError("admission ownership or size is invalid")
    return json.loads(path.read_text())


def claims_for(entry, admission):
    env = admission.get("environment", {})
    if not isinstance(env, dict) or not all(isinstance(v, str) for v in env.values()):
        raise ValueError("admission environment must contain strings")
    allowed = {"COMPANY_OS_BROKER_RUN_GRANT", "COMPANY_OS_BROKER_RUN_GRANT_SIGNATURE", "COMPANY_OS_BROKER_PROVIDER", "COMPANY_OS_BROKER_COMPANY_ID", "COMPANY_OS_BROKER_PRINCIPAL", "COMPANY_OS_BROKER_RUN_ID", "COMPANY_OS_BROKER_MODEL", "COMPANY_OS_BROKER_SCOPES", "COMPANY_OS_BROKER_MCP_TOOLS"}
    allowed.update("COMPANY_OS_BROKER_HOST_MODEL_BINDING_" + field for field in ("SCHEMA", "PROVIDER", "MODEL", "SOURCE", "AUTHORITY", "REFERENCE", "FALLBACK_POLICY", "FALLBACK_REASON", "REQUESTED_MODEL", "EFFECTIVE_MODEL"))
    if any(k not in allowed for k in env):
        raise ValueError("admission contains unrelated process environment overrides")
    encoded = env.get("COMPANY_OS_BROKER_RUN_GRANT", "")
    if not encoded or not env.get("COMPANY_OS_BROKER_RUN_GRANT_SIGNATURE"):
        raise ValueError("server-issued signed admission is required")
    claims = json.loads(base64.urlsafe_b64decode(encoded + "=" * (-len(encoded) % 4)))
    for field in ("company_id", "principal", "provider", "model"):
        if not entry.get(field) or claims.get(field) != entry[field]:
            raise ValueError(f"explicit {field} contradicts admission")
    roots = claims.get("workspace_roots")
    if not isinstance(roots, list) or len(roots) != 1 or not isinstance(roots[0], str) or not Path(roots[0]).is_absolute():
        raise ValueError("admission must bind one exact absolute workspace")
    if entry["provider"] not in HARNESSES or not claims.get("run_id"):
        raise ValueError("unsupported harness or absent run identity")
    # The broker independently checks the signature, policy, expiry, host binding,
    # credential isolation, workspace and scope; local decoding grants no authority.
    return env, claims


def installed_metadata(harness):
    executable = shutil.which(HARNESSES[harness])
    if not executable:
        return {"installed": False, "auth_readiness": "unknown", "reason": "cli_missing"}
    try:
        version = subprocess.run([executable, "--version"], capture_output=True, timeout=10, check=False)
        match = re.search(r"\b\d+\.\d+\.\d+\b", version.stdout.decode(errors="replace"))
        auth = "unknown"
        auth_basis = "no_safe_auth_status_command"
        if harness in ("codex", "claude-code"):
            auth_args = ["login", "status"] if harness == "codex" else ["auth", "status", "--json"]
            observed = subprocess.run([executable] + auth_args, capture_output=True, timeout=10, check=False)
            if harness == "codex":
                auth = "cli_logged_in" if observed.returncode == 0 else "cli_login_unavailable"
            else:
                try:
                    logged_in = json.loads(observed.stdout).get("loggedIn")
                    auth = "cli_logged_in" if logged_in is True else "cli_login_unavailable" if logged_in is False else "unknown"
                except (ValueError, AttributeError):
                    auth = "unknown"
            auth_basis = "local_cli_status_only_not_provider_admission_or_runtime"
        return {"installed": True, "executable": str(Path(executable).resolve()),
                "executable_sha256": sha(Path(executable).resolve().read_bytes()),
                "version": match.group(0) if match else None, "version_exit": version.returncode,
                "auth_readiness": auth, "auth_basis": auth_basis, "reason": "metadata_is_not_credentialed_runtime_proof"}
    except (OSError, subprocess.TimeoutExpired):
        return {"installed": True, "auth_readiness": "unknown", "reason": "cli_metadata_probe_failed"}


def safe_event(frame):
    # ACP tool output and user/model text may contain secrets. Store only protocol
    # structure and hashes; trusted ledger receipts remain the outcome authority.
    event = {"frame_sha256": sha(json.dumps(frame, sort_keys=True).encode())}
    for key in ("id", "method"):
        if isinstance(frame.get(key), (str, int)):
            event[key] = frame[key]
    if isinstance(frame.get("error"), dict):
        event["error_code"] = frame["error"].get("code")
    result = frame.get("result")
    if isinstance(result, dict) and isinstance(result.get("stopReason"), str):
        event["stop_reason"] = result["stopReason"]
    event["received_at"] = datetime.now(timezone.utc).isoformat()
    return event


class RefuseRedirects(HTTPRedirectHandler):
    def redirect_request(self, request, response, code, message, headers, new_url):
        # Bearer/principal authority belongs to the explicit host; never forward
        # it to a Location target, including redirects on the same host.
        return None


def ledger_readback(api_base, company, run):
    parsed = urlparse(api_base)
    if parsed.scheme not in ("http", "https") or parsed.username or parsed.password or parsed.query:
        raise ValueError("API base must not embed credentials or query parameters")
    if not parsed.hostname or parsed.fragment:
        raise ValueError("API base requires a host and must not contain a fragment")
    try:
        loopback = ip_address(parsed.hostname).is_loopback
    except ValueError:
        loopback = parsed.hostname.lower() == "localhost"
    if parsed.scheme == "http" and not loopback:
        raise ValueError("Remote ledger origins require HTTPS")
    bearer = os.environ.get("HSM_COMPANY_API_BEARER_TOKEN") or os.environ.get("HSM_COMPANY_API_BEARER")
    principal = os.environ.get("HSM_COMPANY_PRINCIPAL_TOKEN") or os.environ.get("HSM_PRINCIPAL_TOKEN")
    if not bearer or not principal:
        raise ValueError("ledger readback requires host-controlled transport and principal credentials")
    request = Request(f"{api_base.rstrip('/')}/api/company/companies/{company}/agent-runs/{run}/story",
                      headers={"Authorization": f"Bearer {bearer}", "X-HSM-Principal-Token": principal})
    try:
        with build_opener(RefuseRedirects()).open(request, timeout=15) as response:
            raw = response.read(8 * 1024 * 1024 + 1)
    except HTTPError as error:
        error.close()
        raise
    if len(raw) > 8 * 1024 * 1024:
        raise ValueError("ledger proof exceeds bound")
    story = json.loads(raw)
    if story.get("scope", {}).get("company_id") != company or story.get("scope", {}).get("run_id") != run:
        raise ValueError("ledger story identity contradicts admitted run")
    return {"readback_sha256": sha(raw), "observed": {
        "schema": story.get("schema"), "company_id": company, "run_id": run,
        "run_status": story.get("run", {}).get("status"),
        "terminal": story.get("run", {}).get("terminal"),
        "execution_integrity_state": story.get("trust", {}).get("execution_integrity", {}).get("state"),
        "outcome_quality_state": story.get("trust", {}).get("outcome_quality", {}).get("state"),
        "claim_checks": [{k: check[k] for k in ("code", "status", "reason_code", "evidence_refs") if k in check}
                         for check in story.get("claim_checks", [])],
        "terminal_receipt_count": len(story.get("receipts", {}).get("terminal_run_receipts", [])),
        "projection_degraded": story.get("projection", {}).get("degraded"),
    }}


def run_entry(entry, api_base):
    admission = private_json(entry["admission_file"])
    admitted_env, claims = claims_for(entry, admission)
    scenario = entry["scenario"]
    if scenario not in SCENARIOS:
        raise ValueError("unsupported scenario")
    deadline_seconds = entry.get("timeout_seconds", 60)
    if not isinstance(deadline_seconds, int) or not 1 <= deadline_seconds <= 120:
        raise ValueError("scenario deadline must be 1..120 seconds")
    prompt = entry.get("prompt")
    if not isinstance(prompt, str) or not prompt.strip() or len(prompt) > 16384:
        raise ValueError("explicit bounded acceptance prompt is required")
    # Readiness of Company OS credentials before any provider spend. This
    # observes only this already-admitted run and does not create a new run.
    before = ledger_readback(api_base, claims["company_id"], claims["run_id"])
    broker = ROOT / "scripts/company-os-provider-broker"
    env = {k: v for k, v in os.environ.items() if k in ("PATH", "HOME", "TMPDIR", "CARGO_HOME", "RUSTUP_HOME", "HSM_COMPANY_OS_AUTH_HOME")}
    env.update(admitted_env)
    # Test-only executable overrides can otherwise be reconstructed from .env.
    # Real acceptance uses installed harness defaults and existing host login stores.
    env["COMPANY_OS_BROKER_ENV_FILE"] = os.devnull
    process = subprocess.Popen([str(broker), "--provider", entry["provider"], "--protocol", "acp"],
                               stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                               env=env, start_new_session=True, text=True, bufsize=1)
    frames, events = queue.Queue(), []
    diagnostics = hashlib.sha256()

    def stdout_reader():
        for line in process.stdout:
            try:
                frame = json.loads(line)
                events.append(safe_event(frame))
                frames.put(frame)
            except (ValueError, TypeError):
                diagnostics.update(line.encode())

    def stderr_reader():
        for line in process.stderr:
            diagnostics.update(line.encode())

    readers = [threading.Thread(target=stdout_reader, daemon=True), threading.Thread(target=stderr_reader, daemon=True)]
    for reader in readers:
        reader.start()
    deadline, intervention = time.monotonic() + deadline_seconds, None

    def send(frame):
        process.stdin.write(json.dumps(frame) + "\n")
        process.stdin.flush()

    def response(request_id):
        while time.monotonic() < deadline:
            try:
                frame = frames.get(timeout=min(0.2, max(0.01, deadline-time.monotonic())))
            except queue.Empty:
                if process.poll() is not None:
                    raise RuntimeError("broker_exited_before_protocol_completion")
                continue
            if frame.get("id") == request_id:
                if "error" in frame:
                    raise RuntimeError("acp_request_refused")
                return frame.get("result", {})
        raise TimeoutError("acceptance_deadline")

    protocol_complete = False
    try:
        send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1, "clientCapabilities": {}}})
        response(1)
        send({"jsonrpc": "2.0", "id": 2, "method": "session/new", "params": {"cwd": claims["workspace_roots"][0], "mcpServers": []}})
        session = response(2)["sessionId"]
        send({"jsonrpc": "2.0", "id": 3, "method": "session/prompt", "params": {"sessionId": session, "prompt": [{"type": "text", "text": prompt}]}})
        if scenario in ("cancel", "crash"):
            delay = entry.get("intervention_after_seconds", 1)
            if not isinstance(delay, (int, float)) or not 0 < delay < deadline_seconds:
                raise ValueError("intervention delay must fit the scenario deadline")
            time.sleep(delay)
            if scenario == "cancel":
                send({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": session}})
                intervention = "acp_cancel_sent"
            else:
                os.killpg(process.pid, signal.SIGKILL)
                intervention = "owned_broker_process_group_killed"
        if scenario != "crash":
            response(3)
            protocol_complete = True
    except (TimeoutError, RuntimeError, ValueError, KeyError, BrokenPipeError) as error:
        intervention = intervention or type(error).__name__
    finally:
        try:
            process.stdin.close()
        except (BrokenPipeError, OSError):
            pass
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            os.killpg(process.pid, signal.SIGTERM)
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                os.killpg(process.pid, signal.SIGKILL)
                process.wait(timeout=5)
        for reader in readers:
            reader.join(timeout=5)
        if any(reader.is_alive() for reader in readers):
            raise RuntimeError("owned_protocol_reader_did_not_join")
    after = ledger_readback(api_base, claims["company_id"], claims["run_id"])
    mechanism = (scenario == "normal" and protocol_complete) or (scenario == "cancel" and intervention == "acp_cancel_sent") or (scenario == "crash" and intervention == "owned_broker_process_group_killed") or (scenario == "timeout" and intervention == "TimeoutError")
    # Provider-failure injection and approval continuation need explicit external
    # authority/effect evidence; a normal prompt never qualifies those cells.
    # Never infer approval continuation or terminal settlement from process exit.
    # A separate authoritative evidence review must bind the ledger readback.
    return {"provider": entry["provider"], "model": entry["model"], "principal": entry["principal"],
            "company_id": entry["company_id"], "run_id": claims["run_id"], "scenario": scenario,
            "status": "needs_review" if mechanism else "blocked", "evidence_kind": "live", "protocol_completed": protocol_complete,
            "scenario_mechanism_observed": mechanism,
            "broker_exit": process.returncode, "intervention": intervention,
            "broker_env_file_disabled": True,
            "events": events, "diagnostic_sha256": diagnostics.hexdigest(),
            "pre_run_story_sha256": before["readback_sha256"], "post_run_story_sha256": after["readback_sha256"],
            "ledger_observation": after["observed"],
            "reason": "independent_ledger_review_required" if mechanism else "scenario_specific_authority_or_failure_injection_missing",
            "claim_boundary": "Real broker execution and ledger readback, not automatic approval/receipt/settlement parity or customer acceptance."}


def write_immutable(path, document):
    data = (json.dumps(document, indent=2, sort_keys=True) + "\n").encode()
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "wb") as stream:
        stream.write(data)
    return sha(data)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", required=True)
    parser.add_argument("--plan")
    parser.add_argument("--execute", action="store_true")
    args = parser.parse_args()
    output = Path(args.output)
    if output.exists():
        parser.error("output already exists; acceptance reports are immutable")
    metadata = {h: installed_metadata(h) for h in HARNESSES}
    entries = []
    if args.execute:
        if not args.plan:
            parser.error("--execute requires an explicit admitted plan")
        plan = private_json(args.plan)
        cases = plan.get("cases", [])
        if not isinstance(cases, list) or not 1 <= len(cases) <= 24:
            parser.error("plan must contain 1..24 bounded cases")
        for entry in cases:
            try:
                entries.append(run_entry(entry, plan["api_base"]))
            except (ValueError, OSError, KeyError, RuntimeError) as error:
                entries.append({"provider": entry.get("provider"), "scenario": entry.get("scenario"),
                                "status": "blocked", "reason": type(error).__name__,
                                "diagnostic_sha256": sha(str(error).encode())})
    else:
        entries = [{"provider": h, "status": "blocked", "reason": "explicit_admitted_provider_model_plan_required"} for h in HARNESSES]
    exercised = {(case.get("provider"), case.get("scenario")) for case in entries if case.get("evidence_kind") == "live" and case.get("scenario_mechanism_observed") is True}
    missing = [{"provider": h, "scenario": scenario} for h in HARNESSES for scenario in SCENARIOS if (h, scenario) not in exercised]
    report = {"schema": "hsm.company_os.harness_broker_acceptance.v1",
              "generated_at": datetime.now(timezone.utc).isoformat(), "status": "blocked",
              "collector_sha256": sha(Path(__file__).resolve().read_bytes()),
              "broker_sha256": sha((ROOT / "scripts/company-os-provider-broker").read_bytes()),
              "broker_implementation_sha256": sha((ROOT / "scripts/provider-broker-implementation").read_bytes()),
              "installed_harnesses": metadata, "cases": entries, "missing_runtime_cells": missing,
              "required_harnesses": list(HARNESSES), "required_scenarios": list(SCENARIOS),
              "claim_boundary": "No synthetic signer, fixture adapter, credential contents, or inferred passing maturity evidence. Independent release-bound review/signatures remain required."}
    digest = write_immutable(output, report)
    print(json.dumps({"output": str(output.resolve()), "sha256": digest, "status": report["status"], "cases": len(entries)}))
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
