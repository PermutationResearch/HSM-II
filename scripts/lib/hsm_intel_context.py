#!/usr/bin/env python3
"""
Fetch optional intel prefixes for Company OS console dispatch.

Layers (OpenNeko-style stack on openai/gpt-oss-120b:free):
  codegraph — repo KG / snapshot
  graphjin  — data+code graph (GraphJin gateway when deployed)
  graphify  — company + infra KG
  osiris    — OSINT (opt-in)

Usage:
  python3 scripts/lib/hsm_intel_context.py codegraph --query "…" [--root /path]
  python3 scripts/lib/hsm_intel_context.py graphjin --company-id UUID --query "…" [--root /path]
  python3 scripts/lib/hsm_intel_context.py graphify --company-id UUID --query "…"
  python3 scripts/lib/hsm_intel_context.py osiris --query "…"
  python3 scripts/lib/hsm_intel_context.py prefix --skill-slug repo-intel --company-id UUID --query "…"
"""
from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any, Optional


def _enabled(key: str, default: str = "1") -> bool:
    return os.environ.get(key, default).strip().lower() not in ("0", "false", "no", "off")


def _http_post_json(url: str, body: dict[str, Any], timeout: float = 12.0) -> Optional[dict[str, Any]]:
    data = json.dumps(body).encode()
    req = urllib.request.Request(
        url.rstrip("/"),
        data=data,
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            return json.loads(resp.read().decode())
    except (urllib.error.URLError, TimeoutError, json.JSONDecodeError, OSError):
        return None


def _format_block(title: str, text: str, max_chars: int = 6000) -> str:
    t = (text or "").strip()
    if not t:
        return ""
    if len(t) > max_chars:
        t = t[: max_chars - 20] + "\n…(truncated)"
    return f"## {title}\n\n{t}\n"


def _graphql_error_summary(errors: Any) -> list[str]:
    """Keep bounded, display-safe GraphQL partial-response diagnostics."""
    if not isinstance(errors, list):
        return []
    summaries: list[str] = []
    for error in errors[:10]:
        if not isinstance(error, dict):
            continue
        raw_message = error.get("message")
        message = " ".join(raw_message.split())[:300] if isinstance(raw_message, str) else "GraphQL error"
        extensions = error.get("extensions")
        code = extensions.get("code") if isinstance(extensions, dict) else None
        prefix = f"[{str(code)[:80]}] " if isinstance(code, (str, int)) else ""
        summaries.append(f"- {prefix}{message}")
    return summaries


def _format_graphql_response(response: Any) -> str:
    """Render an honest, bounded GraphQL complete/partial/failed result."""
    if not isinstance(response, dict):
        return ""
    data = response.get("data")
    errors = _graphql_error_summary(response.get("errors"))
    if isinstance(data, dict):
        sections = [f"Status: {'partial' if errors else 'complete'}"]
        if errors:
            sections.append(
                "PARTIAL RESPONSE — GraphQL reported errors; do not treat this context "
                "as complete:\n" + "\n".join(errors)
            )
        sections.append(json.dumps(data, ensure_ascii=False, indent=2)[:5500])
        return "\n\n".join(sections)
    if errors:
        return (
            "Status: failed\n\n"
            "FAILED RESPONSE — GraphQL returned no usable data:\n"
            + "\n".join(errors)
        )
    return ""


def _snapshot_path() -> Optional[Path]:
    raw = os.environ.get("HSM_CODEGRAPH_SNAPSHOT_PATH", "").strip()
    if not raw:
        return None
    p = Path(raw).expanduser()
    return p if p.is_file() else None


def fetch_codegraph_context(query: str, root: Optional[str] = None) -> str:
    if not _enabled("HSM_CODEGRAPH_ENABLED"):
        return ""

    snap = _snapshot_path()
    if snap:
        try:
            data = json.loads(snap.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            data = {}
        parts: list[str] = []
        if isinstance(data.get("summary"), str):
            parts.append(data["summary"])
        risks = data.get("risks") or data.get("architecture_risks")
        if isinstance(risks, list):
            for i, r in enumerate(risks[:5], 1):
                if isinstance(r, dict):
                    parts.append(
                        f"{i}. {r.get('title', r.get('name', 'risk'))}: {r.get('detail', r.get('evidence', ''))}"
                    )
                elif isinstance(r, str):
                    parts.append(f"{i}. {r}")
        modules = data.get("modules")
        if isinstance(modules, list) and modules:
            parts.append("Modules: " + ", ".join(str(m) for m in modules[:20]))
        if parts:
            return _format_block("Pre-indexed codebase (codegraph snapshot)", "\n".join(parts))

    base = os.environ.get("HSM_CODEGRAPH_URL", "").strip()
    if base:
        endpoint = base if base.endswith("/query") else f"{base.rstrip('/')}/query"
        body: dict[str, Any] = {"query": query}
        if root:
            body["root"] = root
        resp = _http_post_json(endpoint, body)
        if resp:
            text = resp.get("context") or resp.get("text") or resp.get("answer")
            if isinstance(text, str) and text.strip():
                return _format_block("Pre-indexed codebase (codegraph)", text)
            if isinstance(resp.get("risks"), list):
                lines = [json.dumps(r, ensure_ascii=False)[:400] for r in resp["risks"][:5]]
                return _format_block("Pre-indexed codebase (codegraph)", "\n".join(lines))

    cli = os.environ.get("HSM_CODEGRAPH_CLI", "codegraph").strip()
    if cli and shutil.which(cli.split()[0]):
        cmd = [cli, "query", "--json", query]
        if root:
            cmd.extend(["--root", root])
        try:
            proc = subprocess.run(
                cmd,
                capture_output=True,
                text=True,
                timeout=int(os.environ.get("HSM_CODEGRAPH_CLI_TIMEOUT_SEC", "30")),
                cwd=root or None,
            )
            if proc.stdout.strip():
                return _format_block("Pre-indexed codebase (codegraph CLI)", proc.stdout.strip())
        except (subprocess.TimeoutExpired, OSError):
            pass
    return ""


def fetch_graphify_context(company_id: str, query: str) -> str:
    if not _enabled("HSM_GRAPHIFY_ENABLED"):
        return ""

    base = os.environ.get("HSM_GRAPHIFY_URL", "").strip()
    if base:
        endpoint = base if "company-context" in base else f"{base.rstrip('/')}/company-context"
        resp = _http_post_json(
            endpoint,
            {"company_id": company_id, "query": query},
            timeout=float(os.environ.get("HSM_GRAPHIFY_HTTP_TIMEOUT_SEC", "15")),
        )
        if resp:
            text = resp.get("context") or resp.get("text") or resp.get("summary")
            if isinstance(text, str) and text.strip():
                return _format_block("Company graph (graphify)", text)

    cli = os.environ.get("HSM_GRAPHIFY_CLI", "graphify").strip()
    if cli and shutil.which(cli.split()[0]):
        try:
            proc = subprocess.run(
                [cli, "company-context", "--company-id", company_id, "--query", query, "--json"],
                capture_output=True,
                text=True,
                timeout=int(os.environ.get("HSM_GRAPHIFY_CLI_TIMEOUT_SEC", "45")),
            )
            if proc.stdout.strip():
                return _format_block("Company graph (graphify CLI)", proc.stdout.strip())
        except (subprocess.TimeoutExpired, OSError):
            pass
    return ""


def _graphjin_skills() -> set[str]:
    raw = os.environ.get(
        "HSM_GRAPHJIN_SKILLS",
        os.environ.get("HSM_GRAPHIFY_SKILLS", "orchestrate-review,repo-intel"),
    ).strip()
    return {s.strip() for s in raw.split(",") if s.strip()}


def fetch_graphjin_context(company_id: str, query: str, root: Optional[str] = None) -> str:
    """GraphJin / CodeSQL company context (HTTP, CLI, or offline snapshot)."""
    if not _enabled("HSM_GRAPHJIN_ENABLED", "0"):
        return ""

    snap_raw = os.environ.get("HSM_GRAPHJIN_SNAPSHOT_PATH", "").strip()
    if snap_raw:
        p = Path(snap_raw).expanduser()
        if p.is_file():
            try:
                data = json.loads(p.read_text(encoding="utf-8"))
            except (OSError, json.JSONDecodeError):
                data = {}
            parts: list[str] = []
            if isinstance(data.get("summary"), str):
                parts.append(data["summary"])
            hints = data.get("schema_hints") or data.get("tables") or data.get("gj_tables")
            if isinstance(hints, list) and hints:
                parts.append("Schema: " + ", ".join(str(h) for h in hints[:24]))
            refs = data.get("code_refs") or data.get("codesql_refs")
            if isinstance(refs, list) and refs:
                for i, r in enumerate(refs[:8], 1):
                    if isinstance(r, dict):
                        parts.append(
                            f"{i}. {r.get('path', r.get('file', '?'))}: "
                            f"{r.get('symbol', r.get('detail', ''))}"
                        )
                    elif isinstance(r, str):
                        parts.append(f"{i}. {r}")
            if parts:
                return _format_block("Data + code graph (graphjin snapshot)", "\n".join(parts))

    base = os.environ.get("HSM_GRAPHJIN_URL", "").strip()
    if base:
        endpoint = base
        if "company-context" not in base and not base.endswith("/graphql"):
            endpoint = f"{base.rstrip('/')}/company-context"
        body: dict[str, Any] = {"company_id": company_id, "query": query}
        if root:
            body["root"] = root
        resp = _http_post_json(
            endpoint,
            body,
            timeout=float(os.environ.get("HSM_GRAPHJIN_HTTP_TIMEOUT_SEC", "20")),
        )
        if resp:
            text = resp.get("context") or resp.get("text") or resp.get("summary")
            if isinstance(text, str) and text.strip():
                return _format_block("Data + code graph (graphjin)", text)

    gql_url = os.environ.get("HSM_GRAPHJIN_GRAPHQL_URL", "").strip()
    if gql_url:
        gql_query = os.environ.get("HSM_GRAPHJIN_GRAPHQL_QUERY", "").strip()
        if gql_query:
            payload = {"query": gql_query, "variables": {"companyId": company_id, "q": query}}
            resp = _http_post_json(
                gql_url,
                payload,
                timeout=float(os.environ.get("HSM_GRAPHJIN_HTTP_TIMEOUT_SEC", "20")),
            )
            rendered = _format_graphql_response(resp)
            if rendered:
                return _format_block(
                    "Data + code graph (graphjin GraphQL)",
                    rendered,
                )

    cli = os.environ.get("HSM_GRAPHJIN_CLI", "graphjin").strip()
    if cli and shutil.which(cli.split()[0]):
        cmd = [cli, "company-context", "--company-id", company_id, "--query", query, "--json"]
        if root:
            cmd.extend(["--root", root])
        try:
            proc = subprocess.run(
                cmd,
                capture_output=True,
                text=True,
                timeout=int(os.environ.get("HSM_GRAPHJIN_CLI_TIMEOUT_SEC", "45")),
                cwd=root or None,
            )
            if proc.stdout.strip():
                return _format_block("Data + code graph (graphjin CLI)", proc.stdout.strip())
        except (subprocess.TimeoutExpired, OSError):
            pass
    return ""


def build_intel_prefix(
    skill_slug: str,
    company_id: str,
    query: str,
    root: Optional[str] = None,
) -> str:
    """Assemble intel blocks for console + meta-harness (same order as TS helper)."""
    parts: list[str] = []
    graphjin_hit = False

    if skill_slug == "repo-intel" and _enabled("HSM_CODEGRAPH_ENABLED"):
        block = fetch_codegraph_context(query, root)
        if block:
            parts.append(block)

    if _graphjin_skills() and skill_slug in _graphjin_skills() and _enabled("HSM_GRAPHJIN_ENABLED", "0"):
        block = fetch_graphjin_context(company_id, query, root)
        if block:
            parts.append(block)
            graphjin_hit = True

    graphify_skills = {
        s.strip()
        for s in os.environ.get("HSM_GRAPHIFY_SKILLS", "orchestrate-review,repo-intel").split(",")
        if s.strip()
    }
    skip_graphify = graphjin_hit and _enabled("HSM_GRAPHJIN_SKIP_GRAPHIFY_WHEN_HIT", "1")
    if (
        not skip_graphify
        and skill_slug in graphify_skills
        and _enabled("HSM_GRAPHIFY_ENABLED")
    ):
        block = fetch_graphify_context(company_id, query)
        if block:
            parts.append(block)

    if skill_slug == "osiris-intel" and _enabled("HSM_OSIRIS_ENABLED", "0"):
        block = fetch_osiris_context(query)
        if block:
            parts.append(block)

    return "\n\n".join(parts)


def fetch_osiris_context(query: str) -> str:
    if not _enabled("HSM_OSIRIS_ENABLED", "0"):
        return ""

    base = os.environ.get("HSM_OSIRIS_URL", "").strip()
    if base:
        endpoint = base if base.endswith("/query") else f"{base.rstrip('/')}/query"
        resp = _http_post_json(endpoint, {"query": query})
        if resp:
            text = resp.get("context") or resp.get("text") or resp.get("report")
            if isinstance(text, str) and text.strip():
                return _format_block("OSINT context (osiris)", text)

    cli = os.environ.get("HSM_OSIRIS_CLI", "osiris").strip()
    if cli and shutil.which(cli.split()[0]):
        try:
            proc = subprocess.run(
                [cli, "query", "--json", query],
                capture_output=True,
                text=True,
                timeout=int(os.environ.get("HSM_OSIRIS_CLI_TIMEOUT_SEC", "60")),
            )
            if proc.stdout.strip():
                return _format_block("OSINT context (osiris CLI)", proc.stdout.strip())
        except (subprocess.TimeoutExpired, OSError):
            pass
    return ""


def main() -> int:
    ap = argparse.ArgumentParser(description="HSM-II intel context fetcher")
    sub = ap.add_subparsers(dest="kind", required=True)

    cg = sub.add_parser("codegraph")
    cg.add_argument("--query", required=True)
    cg.add_argument("--root", default="")

    gf = sub.add_parser("graphify")
    gf.add_argument("--company-id", required=True)
    gf.add_argument("--query", required=True)

    gj = sub.add_parser("graphjin")
    gj.add_argument("--company-id", required=True)
    gj.add_argument("--query", required=True)
    gj.add_argument("--root", default="")

    osr = sub.add_parser("osiris")
    osr.add_argument("--query", required=True)

    pfx = sub.add_parser("prefix")
    pfx.add_argument("--skill-slug", required=True)
    pfx.add_argument("--company-id", required=True)
    pfx.add_argument("--query", required=True)
    pfx.add_argument("--root", default="")

    args = ap.parse_args()
    if args.kind == "codegraph":
        out = fetch_codegraph_context(args.query, args.root or None)
    elif args.kind == "graphjin":
        out = fetch_graphjin_context(args.company_id, args.query, args.root or None)
    elif args.kind == "graphify":
        out = fetch_graphify_context(args.company_id, args.query)
    elif args.kind == "prefix":
        out = build_intel_prefix(
            args.skill_slug,
            args.company_id,
            args.query,
            args.root or None,
        )
    else:
        out = fetch_osiris_context(args.query)
    sys.stdout.write(out)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
