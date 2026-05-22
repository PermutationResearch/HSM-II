"""
persist.py — Persistence layer for meta-harness eval results.

Writes eval runs, per-task scores, failure classifications, and token economics
to Supabase when configured (SUPABASE_URL + SUPABASE_SERVICE_KEY env vars).
Falls back silently to no-op when not configured (local JSON files already exist).

Tables expected in Supabase (create via migration or dashboard):

  eval_runs:
    id              uuid  PK default gen_random_uuid()
    candidate_id    text  NOT NULL
    company_id      text  NOT NULL
    created_at      timestamptz default now()
    mean_score      float4
    finalize_rate   float4
    error_rate      float4
    mean_latency_s  float4
    mean_tool_calls float4
    total_tokens    int4
    mean_tokens_per_task float4
    total_llm_calls int4
    dominant_failure text
    generation      int4
    model           text
    n_tasks         int4

  eval_task_scores:
    id              uuid  PK default gen_random_uuid()
    run_id          uuid  FK -> eval_runs.id
    label           text  NOT NULL
    persona         text
    score           float4
    kpi_score       float4
    finalized       bool
    tool_calls      int4
    latency_s       float4
    error           bool
    failure_type    text
    intervention    text
    scorer          text
    prompt_tokens   int4
    completion_tokens int4
    created_at      timestamptz default now()

  eval_frontier:
    id              uuid  PK default gen_random_uuid()
    candidate_id    text  NOT NULL
    company_id      text  NOT NULL
    mean_score      float4
    mean_latency_s  float4
    total_tokens    int4
    created_at      timestamptz default now()
    is_pareto       bool  default true

Usage:
    from persist import persist_eval_run

    await persist_eval_run(
        candidate_id="gen01_12345",
        company_id="0b1aeb33-...",
        agg={...},
        results=[...],
        taxonomy={...},
        generation=1,
    )
"""

from __future__ import annotations

import os
import sys
from typing import Any, Optional


def _get_client():
    """Get Supabase client if configured. Returns None otherwise."""
    url = os.environ.get("SUPABASE_URL", "").strip()
    key = os.environ.get("SUPABASE_SERVICE_KEY", "").strip()

    if not url or not key:
        return None

    try:
        from supabase import create_client
        return create_client(url, key)
    except ImportError:
        print("[persist] supabase-py not installed — skipping persistence", file=sys.stderr)
        return None
    except Exception as e:
        print(f"[persist] Supabase init failed: {e}", file=sys.stderr)
        return None


async def persist_eval_run(
    candidate_id: str,
    company_id: str,
    agg: dict,
    results: list[dict],
    taxonomy: Optional[dict] = None,
    generation: int = 0,
) -> Optional[str]:
    """
    Persist a complete eval run to Supabase.

    Returns the run UUID if successful, None otherwise.
    Safe to call even without Supabase configured — returns None silently.
    """
    client = _get_client()
    if not client:
        return None

    model = os.environ.get("HSM_AGENT_CHAT_MODEL", "unknown")
    token_usage = agg.get("token_usage", {})
    dominant = (taxonomy or {}).get("dominant_failure", "")

    try:
        # 1. Insert eval run
        run_data = {
            "candidate_id": candidate_id,
            "company_id": company_id,
            "mean_score": agg.get("mean_score", 0),
            "finalize_rate": agg.get("finalize_rate", 0),
            "error_rate": agg.get("error_rate", 0),
            "mean_latency_s": agg.get("mean_latency_s", 0),
            "mean_tool_calls": agg.get("mean_tool_calls", 0),
            "total_tokens": token_usage.get("total_tokens", 0),
            "mean_tokens_per_task": token_usage.get("mean_tokens_per_task", 0),
            "total_llm_calls": token_usage.get("total_llm_calls", 0),
            "dominant_failure": dominant,
            "generation": generation,
            "model": model,
            "n_tasks": agg.get("n", 0),
        }

        run_resp = client.table("eval_runs").insert(run_data).execute()
        run_id = run_resp.data[0]["id"] if run_resp.data else None

        if not run_id:
            print("[persist] Failed to get run_id from insert", file=sys.stderr)
            return None

        # 2. Insert per-task scores
        classifications = (taxonomy or {}).get("classifications", [])
        classif_by_label = {c.get("label", ""): c for c in classifications}

        task_rows = []
        for r in results:
            label = r.get("label", "")
            classif = classif_by_label.get(label, {})
            usage = r.get("usage", {})

            task_rows.append({
                "run_id": run_id,
                "label": label,
                "persona": r.get("persona", ""),
                "score": r.get("score", 0),
                "kpi_score": r.get("kpi_score", 0),
                "finalized": r.get("finalized", False),
                "tool_calls": r.get("tool_calls", 0),
                "latency_s": r.get("latency_s", 0),
                "error": r.get("error", False),
                "failure_type": classif.get("failure_type", ""),
                "intervention": classif.get("intervention", ""),
                "scorer": r.get("scorer", ""),
                "prompt_tokens": usage.get("prompt_tokens", 0),
                "completion_tokens": usage.get("completion_tokens", 0),
            })

        if task_rows:
            client.table("eval_task_scores").insert(task_rows).execute()

        print(f"[persist] Saved eval run {run_id} ({len(task_rows)} tasks)")
        return run_id

    except Exception as e:
        print(f"[persist] Error persisting eval run: {e}", file=sys.stderr)
        return None


async def persist_frontier(
    company_id: str,
    pareto_entries: list[dict],
) -> bool:
    """Persist the current Pareto frontier to Supabase."""
    client = _get_client()
    if not client:
        return False

    try:
        # Mark all existing as non-pareto
        client.table("eval_frontier").update(
            {"is_pareto": False}
        ).eq("company_id", company_id).eq("is_pareto", True).execute()

        # Insert new frontier
        rows = [
            {
                "candidate_id": e["candidate_id"],
                "company_id": company_id,
                "mean_score": e.get("mean_score", 0),
                "mean_latency_s": e.get("mean_latency_s", 0),
                "total_tokens": e.get("total_tokens", 0),
                "is_pareto": True,
            }
            for e in pareto_entries
        ]

        if rows:
            client.table("eval_frontier").insert(rows).execute()
            print(f"[persist] Updated frontier: {len(rows)} Pareto-optimal candidates")

        return True
    except Exception as e:
        print(f"[persist] Error persisting frontier: {e}", file=sys.stderr)
        return False


# SQL migration for reference (run in Supabase SQL editor):
MIGRATION_SQL = """
-- Eval runs table
CREATE TABLE IF NOT EXISTS eval_runs (
    id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    candidate_id    text NOT NULL,
    company_id      text NOT NULL,
    created_at      timestamptz DEFAULT now(),
    mean_score      float4,
    finalize_rate   float4,
    error_rate      float4,
    mean_latency_s  float4,
    mean_tool_calls float4,
    total_tokens    int4 DEFAULT 0,
    mean_tokens_per_task float4 DEFAULT 0,
    total_llm_calls int4 DEFAULT 0,
    dominant_failure text,
    generation      int4 DEFAULT 0,
    model           text,
    n_tasks         int4
);

-- Per-task scores
CREATE TABLE IF NOT EXISTS eval_task_scores (
    id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    run_id          uuid REFERENCES eval_runs(id) ON DELETE CASCADE,
    label           text NOT NULL,
    persona         text,
    score           float4,
    kpi_score       float4,
    finalized       bool,
    tool_calls      int4,
    latency_s       float4,
    error           bool,
    failure_type    text,
    intervention    text,
    scorer          text,
    prompt_tokens   int4 DEFAULT 0,
    completion_tokens int4 DEFAULT 0,
    created_at      timestamptz DEFAULT now()
);

-- Pareto frontier tracking
CREATE TABLE IF NOT EXISTS eval_frontier (
    id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    candidate_id    text NOT NULL,
    company_id      text NOT NULL,
    mean_score      float4,
    mean_latency_s  float4,
    total_tokens    int4 DEFAULT 0,
    created_at      timestamptz DEFAULT now(),
    is_pareto       bool DEFAULT true
);

-- Indexes for time-window queries and dashboard filtering
CREATE INDEX IF NOT EXISTS idx_eval_runs_company_time ON eval_runs(company_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_eval_runs_model ON eval_runs(model, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_eval_task_scores_run ON eval_task_scores(run_id);
CREATE INDEX IF NOT EXISTS idx_eval_task_scores_failure ON eval_task_scores(failure_type, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_eval_frontier_company ON eval_frontier(company_id, is_pareto, created_at DESC);
"""
