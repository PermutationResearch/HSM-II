#!/usr/bin/env python3
"""Unit tests for scripts/lib/hsm_intel_context.py (offline snapshot path)."""
from __future__ import annotations

import json
import os
import tempfile
import unittest
from unittest import mock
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

    def test_graphjin_graphql_preserves_partial_response_errors(self) -> None:
        response = {
            "data": {"companies": [{"id": "co-1"}]},
            "errors": [
                {
                    "message": "  permission   denied for secret field  ",
                    "extensions": {"code": "FORBIDDEN"},
                }
            ],
        }
        env = {
            "HSM_GRAPHJIN_ENABLED": "1",
            "HSM_GRAPHJIN_GRAPHQL_URL": "https://graphjin.invalid/graphql",
            "HSM_GRAPHJIN_GRAPHQL_QUERY": "query Company($companyId: ID!) { company(id: $companyId) { id } }",
            "HSM_GRAPHJIN_CLI": "",
        }
        with mock.patch.dict(os.environ, env, clear=False), mock.patch(
            "hsm_intel_context._http_post_json", return_value=response
        ):
            os.environ.pop("HSM_GRAPHJIN_URL", None)
            os.environ.pop("HSM_GRAPHJIN_SNAPSHOT_PATH", None)
            out = fetch_graphjin_context("co-1", "company")

        self.assertIn("PARTIAL RESPONSE", out)
        self.assertIn("Status: partial", out)
        self.assertIn("[FORBIDDEN] permission denied for secret field", out)
        self.assertIn('\"id\": \"co-1\"', out)

    def test_graphjin_graphql_reports_complete_response(self) -> None:
        response = {"data": {"company": {"id": "co-1"}}}
        env = {
            "HSM_GRAPHJIN_ENABLED": "1",
            "HSM_GRAPHJIN_GRAPHQL_URL": "https://graphjin.invalid/graphql",
            "HSM_GRAPHJIN_GRAPHQL_QUERY": "query Company { company { id } }",
            "HSM_GRAPHJIN_CLI": "",
        }
        with mock.patch.dict(os.environ, env, clear=False), mock.patch(
            "hsm_intel_context._http_post_json", return_value=response
        ):
            os.environ.pop("HSM_GRAPHJIN_URL", None)
            os.environ.pop("HSM_GRAPHJIN_SNAPSHOT_PATH", None)
            out = fetch_graphjin_context("co-1", "company")

        self.assertIn("Status: complete", out)
        self.assertNotIn("PARTIAL RESPONSE", out)

    def test_graphjin_graphql_reports_errors_only_as_failed_and_bounds_details(self) -> None:
        response = {
            "errors": [
                {
                    "message": f"  failure {index}  " + ("x" * 400),
                    "path": ["secret", "internal", index],
                    "extensions": {"code": f"INTERNAL_{index}", "debug": "do-not-leak"},
                }
                for index in range(12)
            ]
        }
        env = {
            "HSM_GRAPHJIN_ENABLED": "1",
            "HSM_GRAPHJIN_GRAPHQL_URL": "https://graphjin.invalid/graphql",
            "HSM_GRAPHJIN_GRAPHQL_QUERY": "query Company { company { id } }",
            "HSM_GRAPHJIN_CLI": "",
        }
        with mock.patch.dict(os.environ, env, clear=False), mock.patch(
            "hsm_intel_context._http_post_json", return_value=response
        ):
            os.environ.pop("HSM_GRAPHJIN_URL", None)
            os.environ.pop("HSM_GRAPHJIN_SNAPSHOT_PATH", None)
            out = fetch_graphjin_context("co-1", "company")

        self.assertIn("Status: failed", out)
        self.assertIn("[INTERNAL_0] failure 0", out)
        self.assertNotIn("INTERNAL_10", out)
        self.assertNotIn("do-not-leak", out)
        self.assertNotIn("secret", out)


if __name__ == "__main__":
    unittest.main()
