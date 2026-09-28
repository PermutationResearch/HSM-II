#!/usr/bin/env python3
"""Build an inert RuntimePolicy candidate from one reviewed prompt proposal.

The output is for an isolated candidate deployment and later comparison with
the runtime's observed policy digest. It never activates policy or grants a
promotion. Other patch surfaces require an explicit live mapping and are
refused by this builder.
"""

from __future__ import annotations

import argparse
import copy
import hashlib
import json
import sys
from pathlib import Path
from typing import Any

from harness_delta_filled import validate_filled_delta

RUNTIME_SCHEMA = "hsm.company_os.runtime_policy.v1"
PROMPT_PROGRAM_SCHEMA = "hsm.company_os.prompt_program.v1"
LAYER_KINDS = {"company", "agent", "work_mode", "role", "task", "experiment"}
MAX_PROMPT_BYTES = 64 * 1024


def _canonical_bytes(value: Any) -> bytes:
    return json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"), allow_nan=False).encode("utf-8")


def runtime_policy_digest(policy: dict[str, Any]) -> str:
    """Match runtime_policy_activation::runtime_policy_digest for JSON values."""
    if not isinstance(policy, dict):
        raise ValueError("RuntimePolicy must be a JSON object")
    raw = _canonical_bytes({"schema": RUNTIME_SCHEMA, "policy": policy})
    return "sha256:" + hashlib.sha256(raw).hexdigest()


def _selected_prompt(filled: dict[str, Any]) -> tuple[str, str]:
    errors = validate_filled_delta(filled)
    if errors:
        raise ValueError("invalid filled delta: " + "; ".join(errors))
    selected = filled.get("prompt_policy_patch")
    proposed = filled.get("proposed_change")
    if (
        not isinstance(selected, dict)
        or selected.get("op") != "suggest"
        or not isinstance(proposed, dict)
        or proposed.get("surface") != "prompt_policy"
    ):
        raise ValueError("cannot map selected patch surface into live RuntimePolicy")
    text = str(selected["text"]).strip()
    version = "harness-candidate-" + hashlib.sha256(text.encode("utf-8")).hexdigest()[:20]
    return text, version


def _validated_layers(policy: dict[str, Any]) -> list[dict[str, str]]:
    program = policy.get("prompt_program")
    if not isinstance(program, dict) or program.get("schema") != PROMPT_PROGRAM_SCHEMA:
        raise ValueError("RuntimePolicy needs a typed prompt_program")
    layers = program.get("layers")
    if not isinstance(layers, list) or not 1 <= len(layers) <= 6:
        raise ValueError("prompt_program needs one to six layers")
    seen: set[str] = set()
    normalized: list[dict[str, str]] = []
    for layer in layers:
        if not isinstance(layer, dict) or set(layer) != {"kind", "version", "content"}:
            raise ValueError("prompt_program layers must have kind, version, and content")
        kind, version, content = (layer.get(key) for key in ("kind", "version", "content"))
        if not isinstance(kind, str) or kind not in LAYER_KINDS or kind in seen:
            raise ValueError("prompt_program has an unsupported or duplicate layer kind")
        if not isinstance(version, str) or not version or len(version) > 128 or not all(
            character.isascii() and (character.isalnum() or character in "._-:") for character in version
        ):
            raise ValueError("prompt_program layer has an invalid version")
        if not isinstance(content, str) or not content.strip():
            raise ValueError("prompt_program layer has empty content")
        seen.add(kind)
        normalized.append({"kind": kind, "version": version, "content": content.strip()})
    if sum(len(layer["content"].encode("utf-8")) for layer in normalized) > MAX_PROMPT_BYTES:
        raise ValueError("prompt_program exceeds the live prompt budget")
    return normalized


def validate_runtime_policy_candidate(policy: dict[str, Any], filled: dict[str, Any]) -> list[str]:
    """Require a full policy with the exact selected prompt in one experiment layer."""
    try:
        text, version = _selected_prompt(filled)
        if not isinstance(policy, dict):
            raise ValueError("RuntimePolicy must be a JSON object")
        if policy.get("schema") == "hsm.company_os_harness_policy.v1":
            raise ValueError("legacy harness policy is not a full RuntimePolicy candidate")
        layers = _validated_layers(policy)
        experiment = [layer for layer in layers if layer["kind"] == "experiment"]
        if len(experiment) != 1 or experiment[0]["content"] != text or experiment[0]["version"] != version:
            raise ValueError("candidate experiment layer does not match the selected filled prompt")
        runtime_policy_digest(policy)
    except (TypeError, ValueError) as error:
        return [str(error)]
    return []


def build_runtime_policy_candidate(base_policy: dict[str, Any], filled: dict[str, Any]) -> dict[str, Any]:
    """Copy a baseline policy and replace only its experiment prompt layer."""
    if not isinstance(base_policy, dict):
        raise ValueError("baseline RuntimePolicy must be a JSON object")
    text, version = _selected_prompt(filled)
    candidate = copy.deepcopy(base_policy)
    program = candidate.get("prompt_program")
    if program is None:
        program = {"schema": PROMPT_PROGRAM_SCHEMA, "layers": []}
        candidate["prompt_program"] = program
    if not isinstance(program, dict) or program.get("schema") != PROMPT_PROGRAM_SCHEMA or not isinstance(program.get("layers"), list):
        raise ValueError("baseline prompt_program has an unsupported shape")
    if program["layers"]:
        _validated_layers(candidate)
    program["layers"] = [
        layer for layer in program["layers"]
        if not (isinstance(layer, dict) and layer.get("kind") == "experiment")
    ] + [{"kind": "experiment", "version": version, "content": text}]
    errors = validate_runtime_policy_candidate(candidate, filled)
    if errors:
        raise ValueError("candidate RuntimePolicy invalid: " + "; ".join(errors))
    if runtime_policy_digest(candidate) == runtime_policy_digest(base_policy):
        raise ValueError("candidate policy did not change the baseline")
    return candidate


def _read_json_file(path: Path) -> tuple[dict[str, Any], bytes]:
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"expected regular non-symlink JSON file: {path}")
    raw = path.read_bytes()
    value = json.loads(raw)
    if not isinstance(value, dict):
        raise ValueError(f"expected JSON object: {path}")
    return value, raw


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base-policy", required=True, type=Path, help="exact baseline RuntimePolicy JSON")
    parser.add_argument("--filled-delta", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path, help="new candidate RuntimePolicy JSON")
    args = parser.parse_args()
    try:
        base, _ = _read_json_file(args.base_policy)
        filled, filled_raw = _read_json_file(args.filled_delta)
        candidate = build_runtime_policy_candidate(base, filled)
        if args.output.exists() or args.output.is_symlink():
            raise ValueError(f"output already exists: {args.output}")
        output = args.output.resolve()
        output.parent.mkdir(parents=True, exist_ok=True)
        output.write_text(json.dumps(candidate, ensure_ascii=False, sort_keys=True, indent=2) + "\n", encoding="utf-8")
        print(json.dumps({
            "schema": "hsm.company_os.harness_candidate_policy_receipt.v1",
            "policy_path": str(output),
            "baseline_policy_digest": runtime_policy_digest(base),
            "candidate_policy_digest": runtime_policy_digest(candidate),
            "filled_delta_sha256": hashlib.sha256(filled_raw).hexdigest(),
            "activation": "none_review_only",
        }, indent=2))
        return 0
    except (OSError, UnicodeDecodeError, json.JSONDecodeError, ValueError) as error:
        print(f"company_os_harness_candidate_policy: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
