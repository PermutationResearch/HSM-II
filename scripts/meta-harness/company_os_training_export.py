#!/usr/bin/env python3
"""Compatibility entry point for the local artifact package."""

from harness_artifacts.cli import run
from harness_artifacts.training_export import (
    REPO as REPO,
    DEFAULT_OUT as DEFAULT_OUT,
    SHARD_SCHEMA as SHARD_SCHEMA,
    MAX_TURNS_JSONL_BYTES as MAX_TURNS_JSONL_BYTES,
    MAX_TURNS_JSONL_LINE_BYTES as MAX_TURNS_JSONL_LINE_BYTES,
    read_jsonl as read_jsonl,
    windows_sliding as windows_sliding,
    turn_to_window_row as turn_to_window_row,
    main as main,
)

if __name__ == "__main__":
    raise SystemExit(run(__file__, main))
