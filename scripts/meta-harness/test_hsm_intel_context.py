#!/usr/bin/env python3
"""Unit tests for scripts/lib/hsm_intel_context.py (offline snapshot path)."""
from __future__ import annotations

import json
import os
import tempfile
import unittest
from pathlib import Path

# Allow import from scripts/lib
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "lib"))

from hsm_intel_context import (  # noqa: E402
    build_intel_prefix,
    fetch_codegraph_context,
    fetch_graphjin_context,
)


class TestHsmIntelContext(unittest.TestCase):
    def test_codegraph_snapshot(self) -> None:
        with tempfile.NamedTemporaryFile("w", suffix=".json", delete=False) as f:
            json.dump(
                {
                    "summary": "Monolith Rust + Next console.",
                    "risks": [{"title": "Large http_api.rs", "detail": "God module"}],
                    "modules": ["company_os", "personal"],
                },
                f,
            )
            snap = f.name
        os.environ["HSM_CODEGRAPH_ENABLED"] = "1"
        os.environ["HSM_CODEGRAPH_SNAPSHOT_PATH"] = snap
        os.environ.pop("HSM_CODEGRAPH_URL", None)
        try:
            out = fetch_codegraph_context("architecture risks")
            self.assertIn("Pre-indexed codebase", out)
            self.assertIn("Monolith", out)
            self.assertIn("http_api", out)
        finally:
            Path(snap).unlink(missing_ok=True)

    def test_graphjin_snapshot(self) -> None:
        with tempfile.NamedTemporaryFile("w", suffix=".json", delete=False) as f:
            json.dump(
                {
                    "summary": "Invoices tie to company_os schema.",
                    "schema_hints": ["invoices.status", "companies.id"],
                    "code_refs": [{"path": "src/company_os/http_api.rs", "symbol": "list_invoices"}],
                },
                f,
            )
            snap = f.name
        os.environ["HSM_GRAPHJIN_ENABLED"] = "1"
        os.environ["HSM_GRAPHJIN_SNAPSHOT_PATH"] = snap
        os.environ.pop("HSM_GRAPHJIN_URL", None)
        try:
            out = fetch_graphjin_context("co-1", "invoice status")
            self.assertIn("graphjin", out.lower())
            self.assertIn("invoices.status", out)
            prefix = build_intel_prefix("repo-intel", "co-1", "risks", None)
            self.assertIn("graphjin", prefix.lower())
        finally:
            Path(snap).unlink(missing_ok=True)


if __name__ == "__main__":
    unittest.main()
