#!/usr/bin/env python3
"""Compatibility entry point for the local artifact package."""

from harness_artifacts.cli import run
from harness_artifacts.eval_pack_to_voice_scenarios import (
    scenarios_from_pack as scenarios_from_pack,
    main as main,
)

if __name__ == "__main__":
    raise SystemExit(run(__file__, main))
