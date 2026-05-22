"""
persist_results.py — ingest GEPA run results into Company OS memory and/or CASS skill proposals

Two modes (controlled by --persist flag):
  memory — ingest best_artifact, run_summary, lineage into Company OS memory
  skill  — propose the winning artifact as a CASS _proposals/ entry (SKILL.md only)
  both   — do both
  none   — skip (dry run)
"""

from __future__ import annotations

import json
import os
import sys
import urllib.request
from datetime import datetime, timezone
from pathlib import Path
from typing import Optional

REPO_ROOT = Path(__file__).resolve().parents[3]
HSM_CONSOLE_URL = os.environ.get("HSM_CONSOLE_URL", "http://127.0.0.1:3847")
SKILLS_DIR = REPO_ROOT / "skills"


def ingest_to_memory(
    company_id: str,
    session_id: str,
    winner_content: str,
    run_summary: str,
    lineage: list,
    artifact_type: str,
    source_label: str,
    seed_score: float,
    winner_score: float,
    prior_artifact_id: Optional[str] = None,
) -> dict:
    """POST the run artifacts to Company OS memory ingest endpoint."""
    run_date = datetime.now(timezone.utc).isoformat()

    # Build the ingest payload for the best artifact
    payload = {
        "content": winner_content,
        "title": f"GEPA run {session_id} — {source_label}",
        "metadata": {
            "type": "gepa_run",
            "session_id": session_id,
            "artifact_type": artifact_type,
            "source": source_label,
            "seed_score": str(round(seed_score, 4)),
            "winner_score": str(round(winner_score, 4)),
            "delta": str(round(winner_score - seed_score, 4)),
            "run_date": run_date,
        },
        "tags": ["gepa_run", f"artifact_type:{artifact_type}", f"session:{session_id}"],
        "temporal_date": run_date,
    }

    # Link to prior run if this was a warm-start
    if prior_artifact_id:
        payload["metadata"]["supersedes"] = prior_artifact_id
        payload["graph_links"] = [
            {
                "artifact_id": prior_artifact_id,
                "relation": "supersedes",
            }
        ]

    url = f"{HSM_CONSOLE_URL}/api/company/companies/{company_id}/memory/ingest/file"
    data = json.dumps(payload).encode()
    req = urllib.request.Request(
        url,
        data=data,
        headers={"Content-Type": "application/json"},
        method="POST",
    )

    try:
        with urllib.request.urlopen(req, timeout=30) as resp:
            result = json.loads(resp.read())
        print(f"✅ Memory ingested: {result.get('artifact_id', 'unknown')}", flush=True)
        return result
    except Exception as e:
        print(f"⚠️  Memory ingest failed: {e} (is hsm_console running?)", flush=True)
        return {"error": str(e)}


def propose_as_skill(
    session_id: str,
    winner_content: str,
    source_label: str,
) -> Optional[Path]:
    """
    Write the winning artifact as a _proposals/ entry in the skill's folder.
    Only applicable when source_label starts with 'skill:'.
    Returns the path written or None.
    """
    if not source_label.startswith("skill:"):
        print(
            f"⚠️  skill persist skipped: source is '{source_label}', not a skill:",
            flush=True,
        )
        return None

    slug = source_label[6:]
    skill_dir = SKILLS_DIR / slug
    proposals_dir = skill_dir / "_proposals"
    proposals_dir.mkdir(parents=True, exist_ok=True)

    ts = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    proposal_path = proposals_dir / f"{ts}-gepa-{session_id[:8]}.SKILL.md"
    proposal_path.write_text(winner_content, encoding="utf-8")

    print(f"✅ Skill proposal written: {proposal_path.relative_to(REPO_ROOT)}", flush=True)
    return proposal_path


def run_persist(
    persist: str,
    result: dict,
    source_label: str,
    artifact_type: str,
    company_id: Optional[str] = None,
    prior_artifact_id: Optional[str] = None,
) -> dict:
    """
    Main entry point. persist ∈ {memory, skill, both, none}.
    Returns a dict with what was persisted.
    """
    if persist == "none":
        print("ℹ️  persist=none, skipping.", flush=True)
        return {}

    persisted: dict = {}

    if persist in ("memory", "both"):
        if not company_id:
            company_id = os.environ.get("HSM_COMPANY_ID")
        if company_id:
            mem_result = ingest_to_memory(
                company_id=company_id,
                session_id=result["session_id"],
                winner_content=result["winner_content"],
                run_summary=result.get("run_summary", ""),
                lineage=result.get("lineage", []),
                artifact_type=artifact_type,
                source_label=source_label,
                seed_score=result["seed_score"],
                winner_score=result["winner_score"],
                prior_artifact_id=prior_artifact_id,
            )
            persisted["memory"] = mem_result
        else:
            print(
                "⚠️  Memory persist skipped: HSM_COMPANY_ID not set. "
                "Set it or pass --company-id.",
                flush=True,
            )

    if persist in ("skill", "both"):
        proposal_path = propose_as_skill(
            session_id=result["session_id"],
            winner_content=result["winner_content"],
            source_label=source_label,
        )
        if proposal_path:
            persisted["skill_proposal"] = str(proposal_path)

    return persisted


if __name__ == "__main__":
    import argparse

    p = argparse.ArgumentParser(description="Persist GEPA run results")
    p.add_argument("result_json", help="Path to result JSON from run_local/run_remote")
    p.add_argument("--persist", default="memory",
                   choices=["memory", "skill", "both", "none"])
    p.add_argument("--source-label", required=True)
    p.add_argument("--artifact-type", default="prompt")
    p.add_argument("--company-id", default=None)
    p.add_argument("--prior-artifact-id", default=None)
    args = p.parse_args()

    result = json.loads(Path(args.result_json).read_text())
    persisted = run_persist(
        persist=args.persist,
        result=result,
        source_label=args.source_label,
        artifact_type=args.artifact_type,
        company_id=args.company_id,
        prior_artifact_id=args.prior_artifact_id,
    )
    print(json.dumps(persisted, indent=2))
