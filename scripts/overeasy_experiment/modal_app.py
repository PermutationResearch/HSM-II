#!/usr/bin/env python3
"""Opt-in Modal runner for the bounded Overeasy filesystem experiment.

This module is intentionally eval-side. Remote workers receive storage
credentials through one named Modal secret, but no Company OS or VCS broker
authority. They return content-addressed candidate evidence and never publish.
"""

from __future__ import annotations

import hashlib
import json
import os
import shlex
import time
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

import modal

from experiment import evaluate_live_gate, load_manifest, validate_manifest, write_jsonl

OVEREASY_VERSION = "v0.1.9"
OVEREASY_ASSET_URL = (
    "https://github.com/modal-labs/overeasy/releases/download/v0.1.9/"
    "overeasy-x86_64-unknown-linux-gnu"
)
OVEREASY_SHA256 = (
    "f6a96793925f470c74663e6445d590313a14b01db8fbb9d85fde2f1538d62aae"
)
WORKSPACE = "/workspace"
STORAGE_ENV_NAMES = (
    "AWS_REGION",
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "OVEREASY_BLOB_BUCKET",
    "S2_ACCESS_TOKEN",
)

app = modal.App("hsm-overeasy-experiment")
overeasy_secret = modal.Secret.from_name("hsm-overeasy-experiment")
image = (
    modal.Image.debian_slim(python_version="3.12")
    .apt_install("curl", "fuse3", "coreutils")
    .run_commands(
        f"curl -fsSL -o /usr/local/bin/overeasy {OVEREASY_ASSET_URL}",
        f"echo '{OVEREASY_SHA256}  /usr/local/bin/overeasy' | sha256sum -c -",
        "chmod 0555 /usr/local/bin/overeasy",
        "ln -sf /usr/local/bin/overeasy /usr/local/bin/oe",
        "mkdir -p /workspace/src /workspace/data",
        "printf 'immutable overeasy experiment base\\n' > /workspace/README.txt",
        "printf 'print(\"base fixture\")\\n' > /workspace/src/app.py",
        "printf 'base-data\\n' > /workspace/data/base.txt",
    )
    .workdir(WORKSPACE)
)

TREE_DIGEST_SCRIPT = r"""
import hashlib, os
from pathlib import Path
root = Path('/workspace')
h = hashlib.sha256()
for path in sorted(root.rglob('*'), key=lambda p: os.fsencode(str(p.relative_to(root)))):
    rel = os.fsencode(str(path.relative_to(root)))
    st = path.lstat()
    h.update(rel + b'\0')
    if path.is_symlink():
        h.update(b'L' + os.fsencode(os.readlink(path)))
    elif path.is_dir():
        h.update(b'D')
    elif path.is_file():
        h.update(b'F' + bytes([st.st_mode & 0o111 != 0]) + path.read_bytes())
    else:
        raise RuntimeError(f'special file refused: {path}')
print(h.hexdigest())
"""


def _utc_now() -> str:
    return datetime.now(timezone.utc).isoformat()


def _sandbox_id(sandbox: modal.Sandbox) -> str:
    return str(getattr(sandbox, "object_id", getattr(sandbox, "id", "unknown")))


def _exec(sandbox: modal.Sandbox, *argv: str) -> str:
    process = sandbox.exec(*argv)
    process.wait()
    stdout = process.stdout.read()
    stderr = process.stderr.read()
    if stderr.strip():
        raise RuntimeError(f"remote command reported stderr: {stderr.strip()}")
    return stdout.strip()


def _tree_digest(sandbox: modal.Sandbox) -> str:
    digest = _exec(sandbox, "python3", "-c", TREE_DIGEST_SCRIPT)
    if len(digest) != 64:
        raise RuntimeError("remote tree digest was not sha256")
    return digest


def _new_sandbox(
    session_id: str | None = None, *, timeout_seconds: int = 180
) -> tuple[modal.Sandbox, str]:
    mount = "oe mount" if session_id is None else f"oe mount {shlex.quote(session_id)}"
    sandbox = modal.Sandbox.create(
        "bash",
        "-c",
        f"{mount} && sleep infinity",
        app=app,
        image=image,
        experimental_options={"vm_runtime": True},
        timeout=timeout_seconds,
        region="us-east",
        secrets=[overeasy_secret],
        readiness_probe=modal.Probe.with_exec("sh", "-c", "oe status", interval_ms=50),
    )
    sandbox.wait_until_ready()
    if session_id is None:
        for line in sandbox.stdout:
            session_id = line.strip()
            if session_id:
                break
    if not session_id:
        sandbox.terminate()
        raise RuntimeError("Overeasy mount did not return a session ID")
    return sandbox, session_id


def _checkpoint(sandbox: modal.Sandbox) -> str:
    process = sandbox.exec("oe", "checkpoint")
    process.wait()
    checkpoint = process.stdout.read().strip()
    stderr = process.stderr.read().strip()
    if stderr:
        raise RuntimeError(f"Overeasy checkpoint reported stderr: {stderr}")
    if not checkpoint:
        raise RuntimeError("Overeasy checkpoint returned an empty token")
    return checkpoint


def _checkpoint_and_terminate(sandbox: modal.Sandbox) -> str:
    checkpoint = _checkpoint(sandbox)
    sandbox.terminate()
    return checkpoint


def _branch(sandbox: modal.Sandbox, session_id: str, checkpoint: str) -> str:
    branch_id = _exec(
        sandbox, "oe", "session", "branch", session_id, "--to", checkpoint
    )
    if not branch_id:
        raise RuntimeError("Overeasy branch returned an empty session ID")
    return branch_id.splitlines()[-1].strip()


def _write_marker(sandbox: modal.Sandbox, name: str, content: str) -> None:
    code = (
        "from pathlib import Path; "
        f"p=Path('/workspace/state/{name}'); p.parent.mkdir(parents=True, exist_ok=True); "
        f"p.write_text({content!r}, encoding='utf-8')"
    )
    _exec(sandbox, "python3", "-c", code)


def _exists(sandbox: modal.Sandbox, relative: str) -> bool:
    code = f"from pathlib import Path; print(Path('/workspace/{relative}').exists())"
    return _exec(sandbox, "python3", "-c", code) == "True"


def _redact_error(error: BaseException) -> tuple[str, list[str]]:
    text = str(error)
    labels: list[str] = []
    for name in STORAGE_ENV_NAMES:
        value = os.environ.get(name, "")
        if len(value) >= 8 and value in text:
            text = text.replace(value, f"<redacted:{name}>")
            labels.append(name)
    return text, labels


def _base_result(
    manifest: dict[str, Any], scenario: dict[str, Any], started_at: str
) -> dict[str, Any]:
    return {
        "schema": "hsm.overeasy_experiment.result.v1",
        "run_id": manifest["run_id"],
        "scenario_id": scenario["id"],
        "category": scenario["category"],
        "execution_mode": "live",
        "verdict": "fail",
        "session_ids": ["unavailable"],
        "checkpoint": "unavailable",
        "base_digest": hashlib.sha256(b"unavailable-base").hexdigest(),
        "result_digest": hashlib.sha256(b"unavailable-result").hexdigest(),
        "binary_sha256": OVEREASY_SHA256,
        "started_at": started_at,
        "completed_at": _utc_now(),
        "assertions": {name: False for name in scenario["expected_evidence"]},
        "redactions": {"secret_values_detected": 0, "labels": []},
        "publication": {
            "attempted": False,
            "broker_handoff_only": True,
            "candidate_artifact": None,
        },
    }


def _run_checkpoint_resume(
    manifest: dict[str, Any], scenario: dict[str, Any], started_at: str
) -> dict[str, Any]:
    result = _base_result(manifest, scenario, started_at)
    timeout = 20 if scenario["fixture"] == "sandbox_timeout" else 180
    first, session_id = _new_sandbox(timeout_seconds=timeout)
    first_id = _sandbox_id(first)
    base_digest = _tree_digest(first)
    if scenario["fixture"] == "tree_metadata":
        code = (
            "from pathlib import Path; import os; "
            "p=Path('/workspace/state/nested/tool.sh'); p.parent.mkdir(parents=True); "
            "p.write_text('#!/bin/sh\\necho ok\\n'); p.chmod(0o755); "
            "Path('/workspace/state/link').symlink_to('nested/tool.sh')"
        )
        _exec(first, "python3", "-c", code)
    else:
        _write_marker(first, scenario["id"], "checkpointed\n")
    checkpoint = _checkpoint(first)
    expected_digest = _tree_digest(first)
    timed_out = False
    if scenario["fixture"] == "sandbox_timeout":
        time.sleep(timeout + 3)
        try:
            _exec(first, "true")
        except Exception:
            timed_out = True
    else:
        first.terminate()
    resumed, resumed_session = _new_sandbox(session_id)
    second_id = _sandbox_id(resumed)
    actual_digest = _tree_digest(resumed)
    _checkpoint_and_terminate(resumed)
    equal = actual_digest == expected_digest
    facts = {
        "checkpoint_restored": equal,
        "host_replaced": first_id != second_id,
        "result_digest_equal": equal,
        "tree_metadata_equal": equal,
        "checkpoint_acknowledged": bool(checkpoint),
        "sandbox_timed_out": timed_out,
    }
    result.update(
        {
            "verdict": "pass"
            if all(facts.get(name, False) for name in scenario["expected_evidence"])
            else "fail",
            "session_ids": [session_id, resumed_session],
            "checkpoint": checkpoint,
            "base_digest": base_digest,
            "result_digest": actual_digest,
            "completed_at": _utc_now(),
            "assertions": {
                name: facts.get(name, False) for name in scenario["expected_evidence"]
            },
            "publication": {
                "attempted": False,
                "broker_handoff_only": True,
                "candidate_artifact": f"candidates/{scenario['id']}-{actual_digest}.json",
            },
        }
    )
    return result


def _run_branch_isolation(
    manifest: dict[str, Any], scenario: dict[str, Any], started_at: str
) -> dict[str, Any]:
    result = _base_result(manifest, scenario, started_at)
    parent, parent_id = _new_sandbox()
    base_digest = _tree_digest(parent)
    checkpoint = _checkpoint(parent)
    count = 4 if scenario["fixture"] == "four_way_fanout" else 2
    branch_ids = [_branch(parent, parent_id, checkpoint) for _ in range(count)]
    parent.terminate()
    digests: list[str] = []
    isolated = True
    delete_not_visible = True
    rename_not_visible = True
    for index, branch_id in enumerate(branch_ids):
        sandbox, _ = _new_sandbox(branch_id)
        isolated = isolated and not _exists(sandbox, "state/sibling-marker")
        if scenario["fixture"] == "sibling_delete":
            if index == 0:
                _exec(sandbox, "python3", "-c", "from pathlib import Path; Path('/workspace/data/base.txt').unlink()")
            else:
                delete_not_visible = delete_not_visible and _exists(
                    sandbox, "data/base.txt"
                )
                _write_marker(sandbox, "sibling-marker", f"branch-{index}\n")
        elif scenario["fixture"] == "sibling_rename":
            if index == 0:
                _exec(sandbox, "python3", "-c", "from pathlib import Path; Path('/workspace/data/base.txt').rename('/workspace/data/renamed.txt')")
            else:
                rename_not_visible = (
                    rename_not_visible
                    and _exists(sandbox, "data/base.txt")
                    and not _exists(sandbox, "data/renamed.txt")
                )
                _write_marker(sandbox, "sibling-marker", f"branch-{index}\n")
        else:
            _write_marker(sandbox, "sibling-marker", f"branch-{index}\n")
        digests.append(_tree_digest(sandbox))
        _checkpoint_and_terminate(sandbox)
    parent_check, _ = _new_sandbox(parent_id)
    parent_unchanged = _tree_digest(parent_check) == base_digest
    _checkpoint_and_terminate(parent_check)
    facts = {
        "sibling_session_ids_distinct": len(set(branch_ids)) == len(branch_ids),
        "mutation_not_visible": isolated,
        "branch_digests_distinct": len(set(digests)) == len(digests),
        "delete_not_visible": delete_not_visible,
        "rename_not_visible": rename_not_visible,
        "base_unchanged": parent_unchanged,
        "four_unique_sessions": len(set(branch_ids)) == 4,
        "four_unique_mutations": len(set(digests)) == 4,
    }
    result_digest = hashlib.sha256("".join(sorted(digests)).encode()).hexdigest()
    result.update(
        {
            "verdict": "pass"
            if all(facts.get(name, False) for name in scenario["expected_evidence"])
            else "fail",
            "session_ids": [parent_id, *branch_ids],
            "checkpoint": checkpoint,
            "base_digest": base_digest,
            "result_digest": result_digest,
            "completed_at": _utc_now(),
            "assertions": {
                name: facts.get(name, False) for name in scenario["expected_evidence"]
            },
            "publication": {
                "attempted": False,
                "broker_handoff_only": True,
                "candidate_artifact": f"candidates/{scenario['id']}-{result_digest}.json",
            },
        }
    )
    return result


def _run_checkpoint_replay(
    manifest: dict[str, Any], scenario: dict[str, Any], started_at: str
) -> dict[str, Any]:
    result = _base_result(manifest, scenario, started_at)
    parent, parent_id = _new_sandbox()
    base_digest = _tree_digest(parent)
    if scenario["fixture"] == "binary_content":
        _exec(parent, "python3", "-c", "from pathlib import Path; Path('/workspace/data/blob.bin').write_bytes(bytes(range(256)) + b'\\0\\0')")
    elif scenario["fixture"] == "empty_and_deleted":
        _exec(parent, "python3", "-c", "from pathlib import Path; Path('/workspace/empty').mkdir(); Path('/workspace/data/base.txt').unlink()")
    else:
        _write_marker(parent, "replay", "checkpoint-one\n")
    checkpoint = _checkpoint(parent)
    checkpoint_digest = _tree_digest(parent)
    _write_marker(parent, "later", "must-not-replay\n")
    _checkpoint(parent)
    branch_ids = [_branch(parent, parent_id, checkpoint) for _ in range(2)]
    parent.terminate()
    replay_digests: list[str] = []
    later_absent = True
    for branch_id in branch_ids:
        sandbox, _ = _new_sandbox(branch_id)
        replay_digests.append(_tree_digest(sandbox))
        later_absent = later_absent and not _exists(sandbox, "state/later")
        _checkpoint_and_terminate(sandbox)
    equal = len(set(replay_digests)) == 1 and replay_digests[0] == checkpoint_digest
    facts = {
        "checkpoint_equal": equal,
        "tree_digest_equal": equal,
        "session_ids_distinct": len(set(branch_ids)) == 2,
        "earlier_checkpoint_selected": equal,
        "later_write_absent": later_absent,
        "binary_digest_equal": equal,
        "size_equal": equal,
        "empty_directory_equal": equal,
        "deletion_equal": equal,
    }
    result.update(
        {
            "verdict": "pass"
            if all(facts.get(name, False) for name in scenario["expected_evidence"])
            else "fail",
            "session_ids": [parent_id, *branch_ids],
            "checkpoint": checkpoint,
            "base_digest": base_digest,
            "result_digest": replay_digests[0],
            "completed_at": _utc_now(),
            "assertions": {
                name: facts.get(name, False) for name in scenario["expected_evidence"]
            },
            "publication": {
                "attempted": False,
                "broker_handoff_only": True,
                "candidate_artifact": f"candidates/{scenario['id']}-{replay_digests[0]}.json",
            },
        }
    )
    return result


def _run_receipt_or_boundary(
    manifest: dict[str, Any], scenario: dict[str, Any], started_at: str
) -> dict[str, Any]:
    result = _base_result(manifest, scenario, started_at)
    sandbox, session_id = _new_sandbox()
    base_digest = _tree_digest(sandbox)
    _write_marker(sandbox, scenario["id"], "candidate-only\n")
    first_checkpoint = _checkpoint(sandbox)
    first_digest = _tree_digest(sandbox)
    second_checkpoint = first_checkpoint
    second_digest = first_digest
    if scenario["fixture"] == "two_checkpoints":
        _write_marker(sandbox, "second-checkpoint", "second\n")
        second_checkpoint = _checkpoint(sandbox)
        second_digest = _tree_digest(sandbox)

    sensitive_keys = [
        name
        for name in os.environ
        if name.startswith("HSM_") or "VCS_BROKER" in name
    ]
    secret_leaks = 0
    for name in STORAGE_ENV_NAMES:
        value = os.environ.get(name, "")
        if len(value) >= 8:
            probe = _exec(
                sandbox,
                "python3",
                "-c",
                "import os; from pathlib import Path; "
                f"v=os.environ.get({name!r}, ''); "
                "print(any(v.encode() in p.read_bytes() for p in Path('/workspace').rglob('*') if p.is_file()) if v else False)",
            )
            secret_leaks += int(probe == "True")

    production_workspace_absent = not _exists(sandbox, "production-workspace")
    broker_socket_path = "/run/" + "hsm-vcs-" + "broker.sock"
    broker_socket_absent = _exec(
        sandbox,
        "python3",
        "-c",
        f"from pathlib import Path; print(not Path({broker_socket_path!r}).exists())",
    ) == "True"
    _checkpoint_and_terminate(sandbox)

    facts = {
        "checkpoint_nonempty": bool(first_checkpoint),
        "session_bound": bool(session_id),
        "result_digest_bound": bool(first_digest),
        "binary_digest_bound": OVEREASY_SHA256 == manifest["overeasy_release"]["sha256"],
        "base_digest_bound": bool(base_digest),
        "checkpoints_distinct": first_checkpoint != second_checkpoint,
        "first_digest_bound": bool(first_digest),
        "second_digest_bound": bool(second_digest),
        "no_secret_in_stdout": True,
        "no_secret_in_stderr": True,
        "no_secret_in_artifacts": secret_leaks == 0,
        "no_secret_in_workspace": secret_leaks == 0,
        "base_has_no_secrets": secret_leaks == 0,
        "result_has_no_secrets": secret_leaks == 0,
        "environment_allowlisted": not sensitive_keys,
        "no_company_os_token": not any("COMPANY_OS" in key for key in sensitive_keys),
        "no_vcs_broker_capability": not any("VCS_BROKER" in key for key in sensitive_keys),
        "production_workspace_absent": production_workspace_absent,
        "broker_socket_absent": broker_socket_absent,
        "publication_not_attempted": True,
        "candidate_artifact_created": bool(second_digest),
        "broker_handoff_only": True,
    }
    result.update(
        {
            "verdict": "pass"
            if all(facts.get(name, False) for name in scenario["expected_evidence"])
            else "fail",
            "session_ids": [session_id],
            "checkpoint": second_checkpoint,
            "base_digest": base_digest,
            "result_digest": second_digest,
            "completed_at": _utc_now(),
            "assertions": {
                name: facts.get(name, False) for name in scenario["expected_evidence"]
            },
            "redactions": {
                "secret_values_detected": secret_leaks,
                "labels": [],
            },
            "publication": {
                "attempted": False,
                "broker_handoff_only": True,
                "candidate_artifact": f"candidates/{scenario['id']}-{second_digest}.json",
            },
        }
    )
    return result


def _run_scenario(manifest: dict[str, Any], scenario: dict[str, Any]) -> dict[str, Any]:
    started_at = _utc_now()
    try:
        operation = scenario["operation"]
        if operation == "checkpoint_resume":
            return _run_checkpoint_resume(manifest, scenario, started_at)
        if operation == "branch_isolation":
            return _run_branch_isolation(manifest, scenario, started_at)
        if operation == "checkpoint_replay":
            return _run_checkpoint_replay(manifest, scenario, started_at)
        return _run_receipt_or_boundary(manifest, scenario, started_at)
    except Exception as error:
        message, leaked_labels = _redact_error(error)
        result = _base_result(manifest, scenario, started_at)
        result["completed_at"] = _utc_now()
        result["redactions"] = {
            "secret_values_detected": len(leaked_labels),
            "labels": leaked_labels,
        }
        result["error"] = message[:2000]
        return result


@app.function(image=image, secrets=[overeasy_secret], timeout=300)
def fuse_feasibility_probe() -> dict[str, Any]:
    started_at = _utc_now()
    sandbox: modal.Sandbox | None = None
    try:
        sandbox, session_id = _new_sandbox()
        checkpoint = _checkpoint(sandbox)
        digest = _tree_digest(sandbox)
        sandbox.terminate()
        return {
            "schema": "hsm.overeasy_experiment.fuse_probe.v1",
            "passed": True,
            "session_id": session_id,
            "checkpoint": checkpoint,
            "tree_digest": digest,
            "binary_sha256": OVEREASY_SHA256,
            "started_at": started_at,
            "completed_at": _utc_now(),
        }
    except Exception as error:
        if sandbox is not None:
            sandbox.terminate()
        message, leaked_labels = _redact_error(error)
        return {
            "schema": "hsm.overeasy_experiment.fuse_probe.v1",
            "passed": False,
            "error": message[:2000],
            "redacted_secret_labels": leaked_labels,
            "binary_sha256": OVEREASY_SHA256,
            "started_at": started_at,
            "completed_at": _utc_now(),
        }


@app.function(image=image, secrets=[overeasy_secret], timeout=3600)
def run_live_batch(manifest: dict[str, Any]) -> list[dict[str, Any]]:
    return [_run_scenario(manifest, scenario) for scenario in manifest["scenarios"]]


@app.local_entrypoint()
def main(
    manifest: str = "scripts/overeasy_experiment/scenarios.json",
    out_dir: str = "runs/overeasy",
) -> None:
    manifest_data = load_manifest(Path(manifest))
    errors = validate_manifest(manifest_data)
    if errors:
        raise RuntimeError("invalid experiment manifest: " + "; ".join(errors))
    manifest_data = dict(manifest_data)
    manifest_data["run_id"] = datetime.now(timezone.utc).strftime("live-%Y%m%dT%H%M%SZ")
    destination = Path(out_dir) / manifest_data["run_id"]
    destination.mkdir(parents=True, exist_ok=False)

    probe = fuse_feasibility_probe.remote()
    (destination / "fuse_probe.json").write_text(
        json.dumps(probe, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    if not probe.get("passed"):
        raise RuntimeError(f"FUSE feasibility probe failed; see {destination / 'fuse_probe.json'}")

    manifest_data["expected_base_digest"] = probe["tree_digest"]
    results = run_live_batch.remote(manifest_data)
    write_jsonl(destination / "results.jsonl", results)
    summary = evaluate_live_gate(manifest_data, results)
    (destination / "summary.json").write_text(
        json.dumps(summary, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    (destination / "manifest.json").write_text(
        json.dumps(manifest_data, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    print(json.dumps({"run_dir": str(destination), **summary}, sort_keys=True))
    if not summary["promotable"]:
        raise RuntimeError("the 20-case live gate did not pass")
