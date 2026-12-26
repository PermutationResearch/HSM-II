#!/usr/bin/env python3
"""Compatibility entry point for the local artifact package."""

from harness_artifacts.cli import run
from harness_artifacts.training_dry_run import (
    MAX_SHARD_BYTES as MAX_SHARD_BYTES,
    read_json_capped as read_json_capped,
    main as main,
)

if __name__ == "__main__":
    raise SystemExit(run(__file__, main))
