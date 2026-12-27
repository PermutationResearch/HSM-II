#!/usr/bin/env python3
"""Compatibility entry point for the local artifact package."""

from harness_artifacts.cli import run
from harness_artifacts.prm_score import (
    _score_row as _score_row,
    main as main,
)

if __name__ == "__main__":
    raise SystemExit(run(__file__, main))
