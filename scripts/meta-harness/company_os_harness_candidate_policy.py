#!/usr/bin/env python3
"""Compatibility entry point for the local artifact package."""

from harness_artifacts.cli import run
from harness_artifacts.harness_candidate_policy import (
    RUNTIME_SCHEMA as RUNTIME_SCHEMA,
    PROMPT_PROGRAM_SCHEMA as PROMPT_PROGRAM_SCHEMA,
    LAYER_KINDS as LAYER_KINDS,
    MAX_PROMPT_BYTES as MAX_PROMPT_BYTES,
    _canonical_bytes as _canonical_bytes,
    runtime_policy_digest as runtime_policy_digest,
    _selected_prompt as _selected_prompt,
    _validated_layers as _validated_layers,
    validate_runtime_policy_candidate as validate_runtime_policy_candidate,
    build_runtime_policy_candidate as build_runtime_policy_candidate,
    _read_json_file as _read_json_file,
    main as main,
)

if __name__ == "__main__":
    raise SystemExit(run(__file__, main))
