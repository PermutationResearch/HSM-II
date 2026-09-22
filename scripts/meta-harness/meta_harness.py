"""
meta_harness.py — Automated search over the Company OS agent-chat harness.

Applies the Meta-Harness framework (Lee et al., 2026) to HSM-II:
https://arxiv.org/abs/2603.28052

Loop:
  1. Load current harness candidate (starts from baseline_v0)
  2. Run search-set evaluation (N eval turns)
  3. Compute aggregate metrics
  4. Emit proposer context (logs + current harness code snippets)
  5. Claude Code (you) reads, proposes harness edits → new candidate
  6. Repeat

Usage:
    python meta_harness.py --company-id <id> --iterations 3
    python meta_harness.py --company-id <id> --single-turn   # smoke test
    python meta_harness.py --single-turn --min-mean-score 0.6 --min-finalize-rate 1.0  # CI-style gate

State directory: HSM_META_HARNESS_DATA_DIR, else ~/.hsm/meta-harness when writable,
else <repo>/.meta-harness (sandbox/CI).
"""

import argparse
import asyncio
import json
import math
import os
import re
import subprocess
import sys
import time
from datetime import datetime, timezone
from pathlib import Path
from typing import Optional, Tuple

# ── Paths ─────────────────────────────────────────────────────────────────────

REPO_ROOT = Path(__file__).resolve().parents[2]
HARNESS_ROOT = REPO_ROOT / "web/company-console/app/lib"


def _resolve_meta_harness_root() -> Tuple[Path, str]:
    """
    Pick a writable directory for logs, candidates, and frontier state.

    Order:
      1. HSM_META_HARNESS_DATA_DIR if set (explicit override; CI / team policy).
      2. ~/.hsm/meta-harness when home is writable (default on real machines).
      3. <repo>/.meta-harness — sandbox- and CI-friendly (stays inside workspace).

    Returns (root_path, source_label) for status printing.
    """
    env = os.environ.get("HSM_META_HARNESS_DATA_DIR", "").strip()
    if env:
        root = Path(env).expanduser().resolve()
        root.mkdir(parents=True, exist_ok=True)
        return root, "HSM_META_HARNESS_DATA_DIR"

    legacy = Path.home() / ".hsm/meta-harness"
    try:
        legacy.mkdir(parents=True, exist_ok=True)
        probe = legacy / ".write_probe"
        probe.write_text("ok", encoding="utf-8")
        probe.unlink(missing_ok=True)
        return legacy, "~/.hsm/meta-harness"
    except OSError:
        pass

    local = (REPO_ROOT / ".meta-harness").resolve()
    local.mkdir(parents=True, exist_ok=True)
    return local, "repo .meta-harness (home not writable; e.g. sandbox)"


META_HARNESS_ROOT, META_HARNESS_ROOT_SOURCE = _resolve_meta_harness_root()
LOGS_DIR = META_HARNESS_ROOT / "logs"
CANDIDATES_DIR = META_HARNESS_ROOT / "candidates"
FRONTIER_FILE = META_HARNESS_ROOT / "frontier.json"
EVOLUTION_LOG = META_HARNESS_ROOT / "evolution_log.jsonl"

for d in (LOGS_DIR, CANDIDATES_DIR):
    d.mkdir(parents=True, exist_ok=True)

def _base_url() -> str:
    for key in ("HSM_URL", "HSM_CONSOLE_URL", "HSM_COMPANY_API_BASE"):
        v = os.environ.get(key, "").strip()
        if v:
            return v.rstrip("/")
    return "http://127.0.0.1:3847"

HSM_BASE = _base_url()

# ── Eval task set ─────────────────────────────────────────────────────────────
# Each entry: {persona, prompt, label}
# Covers: research, engineering, coordination, stigmergic, analysis

EVAL_TASKS = [
    # Engineering / tool-heavy
    {
        "persona": "cto",
        "prompt": "run repo-intel on this codebase and summarize the top 3 architecture risks",
        "label": "eng_repo_intel",
    },
    {
        "persona": "staff-engineer",
        "prompt": "run validate-delivery on the latest changes and tell me if we're ready to ship",
        "label": "eng_validate_delivery",
    },
    {
        "persona": "cto",
        "prompt": "run orchestrate-review on the recent PRs and flag anything blocking",
        "label": "eng_review",
    },
    # Research / synthesis
    {
        "persona": "research-perf-analyst",
        "prompt": "use your research skills to give me a brief on the current state of agent harness optimization papers",
        "label": "research_harness_papers",
    },
    # Planning / coordination
    {
        "persona": "ceo",
        "prompt": "what are the top 3 priorities for agentsys engineering this week based on current task state?",
        "label": "coord_priorities",
    },
    # Quick operational
    {
        "persona": "qa-release-lead",
        "prompt": "run validate-delivery and give me a pass/fail verdict",
        "label": "qa_validate",
    },
    # Stigmergic / memory
    {
        "persona": "staff-engineer",
        "prompt": "what have you been working on recently? summarize from your notes",
        "label": "stigmergic_recall",
    },
    # Cross-cutting analysis
    {
        "persona": "cto",
        "prompt": "run perf-analyzer and give me the top bottleneck to address",
        "label": "eng_perf",
    },
]

# Paper-aligned minimal search set (Lee et al., 2026 — harness optimizes what is stored,
# retrieved, and shown). Stress three complementary harness axes instead of three similar
# engineering-tool turns:
#   1) tool orchestration   2) synthesis / knowledge use   3) memory / notes recall
PAPER_ALIGNED_SMOKE_LABELS: Tuple[str, ...] = (
    "eng_repo_intel",
    "research_harness_papers",
    "stigmergic_recall",
)

# GEPA-evolved prompts (iter00_180220 failures) — see gepa_task_prompt_optimizer.py
GEPA_SMOKE_LABELS: Tuple[str, ...] = (
    "eng_validate_delivery",
    "qa_validate",
    "eng_perf",
)

DEFAULT_GEPA_OVERRIDES_PATH = REPO_ROOT / "config/gepa-meta-harness-overrides.json"


# Local Ollama: shorter prompts + explicit finalize_response (see config/qwen3-ollama.env).
OLLAMA_PAPER_SMOKE_OVERRIDES: dict[str, str] = {
    "eng_repo_intel": (
        "Use company_memory_search for 'architecture' or 'repo', then list the top 3 risks "
        "in at most 8 bullets and call finalize_response with that summary."
    ),
    "research_harness_papers": (
        "Give a brief on 2 agent-harness optimization ideas (no web required). "
        "At most 6 bullets, then call finalize_response."
    ),
    "stigmergic_recall": (
        "Use company_memory_search for recent work, summarize in at most 5 bullets, "
        "then call finalize_response."
    ),
}

UUID_RE = re.compile(
    r"^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[1-5][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}$"
)


def validate_company_id(raw: str) -> str:
    company_id = raw.strip()
    if not UUID_RE.fullmatch(company_id):
        raise argparse.ArgumentTypeError(
            "--company-id must be a canonical UUID like 0b1aeb33-4f4e-4c70-8d83-a66d087e24c5"
        )
    return company_id


def validate_candidate_id(raw: str) -> str:
    candidate_id = raw.strip()
    if not candidate_id:
        return ""
    if len(candidate_id) > 80 or not re.fullmatch(r"[A-Za-z0-9._-]+", candidate_id):
        raise argparse.ArgumentTypeError(
            "--candidate-id may contain only letters, numbers, dot, underscore, and hyphen"
        )
    return candidate_id



def _ollama_paper_smoke_enabled() -> bool:
    flag = os.environ.get("HSM_META_HARNESS_OLLAMA_PAPER_SMOKE", "").strip().lower()
    if flag in ("0", "false", "no"):
        return False
    if flag in ("1", "true", "yes"):
        return True
    return os.environ.get("HSM_AGENT_CHAT_PROVIDER", "").strip().lower() == "ollama"


def _gepa_overrides_path() -> Path:
    env = os.environ.get("HSM_META_HARNESS_GEPA_OVERRIDES_PATH", "").strip()
    if env:
        return Path(env).expanduser().resolve()
    return DEFAULT_GEPA_OVERRIDES_PATH


def _gepa_overrides_env_enabled() -> bool:
    flag = os.environ.get("HSM_META_HARNESS_GEPA_OVERRIDES", "").strip().lower()
    return flag in ("1", "true", "yes")


def _load_gepa_overrides_map(*, required: bool = False) -> dict[str, str]:
    path = _gepa_overrides_path()
    if not path.is_file():
        if required:
            print(
                f"error: GEPA overrides required but missing at {path} "
                f"(run: python3 scripts/meta-harness/gepa_task_prompt_optimizer.py "
                f"--candidate-dir ~/.hsm/meta-harness/candidates/iter00_180220 --no-llm)",
                file=sys.stderr,
            )
            sys.exit(2)
        return {}
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (json.JSONDecodeError, OSError) as exc:
        msg = f"warning: could not load GEPA overrides from {path}: {exc}"
        if required:
            print(f"error: {msg}", file=sys.stderr)
            sys.exit(2)
        print(msg, file=sys.stderr)
        return {}
    overrides = data.get("overrides")
    if not isinstance(overrides, dict):
        if required:
            print(f"error: GEPA overrides file missing 'overrides' map: {path}", file=sys.stderr)
            sys.exit(2)
        return {}
    out = {str(k): str(v).strip() for k, v in overrides.items() if str(v).strip()}
    if required and not out:
        print(f"error: GEPA overrides file is empty: {path}", file=sys.stderr)
        sys.exit(2)
    return out


def _apply_prompt_overrides(tasks: list, *, apply_gepa: bool = False) -> list:
    """Apply GEPA-evolved prompts (priority) then Ollama paper-smoke hints."""
    gepa_map: dict[str, str] = {}
    if apply_gepa or _gepa_overrides_env_enabled():
        gepa_map = _load_gepa_overrides_map(required=apply_gepa)
    paper_enabled = _ollama_paper_smoke_enabled()
    out: list = []
    for task in tasks:
        row = dict(task)
        label = str(row.get("label") or "")
        if label in gepa_map:
            row["prompt"] = gepa_map[label]
        elif paper_enabled:
            override = OLLAMA_PAPER_SMOKE_OVERRIDES.get(label)
            if override:
                row["prompt"] = override
        out.append(row)
    return out


def select_eval_tasks(args) -> list:
    """Resolve which EVAL_TASKS rows to run from CLI flags."""
    by_label = {t["label"]: t for t in EVAL_TASKS}
    if getattr(args, "gepa_smoke", False):
        out = []
        for lab in GEPA_SMOKE_LABELS:
            if lab not in by_label:
                print(f"error: gepa_smoke label missing from EVAL_TASKS: {lab}", file=sys.stderr)
                sys.exit(2)
            out.append(by_label[lab])
        return _apply_prompt_overrides(out, apply_gepa=True)
    if getattr(args, "paper_smoke", False):
        out = []
        for lab in PAPER_ALIGNED_SMOKE_LABELS:
            if lab not in by_label:
                print(f"error: paper_smoke label missing from EVAL_TASKS: {lab}", file=sys.stderr)
                sys.exit(2)
            out.append(by_label[lab])
        return _apply_prompt_overrides(out, apply_gepa=False)
    if args.single_turn:
        tasks = EVAL_TASKS[:1]
    else:
        n = min(max(1, args.tasks), len(EVAL_TASKS))
        tasks = EVAL_TASKS[:n]
    if _gepa_overrides_env_enabled():
        return _apply_prompt_overrides(tasks, apply_gepa=True)
    return tasks


# ── Harness snapshots ─────────────────────────────────────────────────────────

HARNESS_FILES = [
    HARNESS_ROOT / "agent-chat-stream-server.ts",
]

def snapshot_harness(candidate_dir: Path):
    """Copy current harness files into the candidate directory."""
    for f in HARNESS_FILES:
        if f.exists():
            dest = candidate_dir / f.name
            dest.write_text(f.read_text())

def read_harness_excerpt() -> str:
    """Return key sections of the current harness for proposer context."""
    excerpts = []
    for f in HARNESS_FILES:
        if not f.exists():
            continue
        text = f.read_text()
        lines = text.splitlines()
        # Grab first 80 lines (imports + constants) and buildSystemPrompt/workerCompanionSystemPrompt
        header = "\n".join(lines[:80])
        # Find buildSystemPrompt
        for i, l in enumerate(lines):
            if "buildSystemPrompt" in l or "workerCompanionSystemPrompt" in l or "buildCompactedContextBundle" in l:
                chunk = "\n".join(lines[max(0, i-2):min(len(lines), i+20)])
                excerpts.append(f"// ~line {i} in {f.name}:\n{chunk}")
        excerpts.insert(0, f"// Header of {f.name}:\n{header}")
    return "\n\n---\n\n".join(excerpts)

# ── Single-turn evaluation ─────────────────────────────────────────────────────


def _ollama_prewarm_between_tasks() -> bool:
    flag = os.environ.get("HSM_META_HARNESS_OLLAMA_PREWARM_BETWEEN_TASKS", "").strip().lower()
    if flag in ("0", "false", "no"):
        return False
    if flag in ("1", "true", "yes"):
        return True
    return os.environ.get("HSM_OLLAMA_EVAL", "").strip().lower() in ("1", "true", "yes")


def _looks_like_openrouter_slug(name: str) -> bool:
    return "/" in name or name.endswith(":free")


def _resolve_ollama_chat_model_for_prewarm() -> str:
    """PMRA chat tag for local Ollama harness — never qwen3.5:4b or OpenRouter slugs."""
    default_chat = "qwen3.5:4b"
    provider = os.environ.get("HSM_AGENT_CHAT_PROVIDER", "").strip().lower()
    ollama_eval = os.environ.get("HSM_OLLAMA_EVAL", "").strip().lower() in (
        "1",
        "true",
        "yes",
    )
    if provider != "ollama" and not ollama_eval:
        stale = {"qwen3.5:4b", ""}
        for key in (
            "OLLAMA_MODEL",
            "HSM_AGENT_CHAT_MODEL",
            "HSM_QWEN3_OLLAMA_CHAT",
            "DEFAULT_LLM_MODEL",
        ):
            val = os.environ.get(key, "").strip()
            if val not in stale:
                return val
        return default_chat
    for key in (
        "HSM_QWEN3_OLLAMA_CHAT",
        "OLLAMA_MODEL",
        "HSM_AGENT_CHAT_MODEL",
        "DEFAULT_LLM_MODEL",
    ):
        val = os.environ.get(key, "").strip()
        if not val or val == "qwen3.5:4b" or _looks_like_openrouter_slug(val):
            continue
        return val
    return default_chat


def _ollama_chat_model_env() -> dict:
    """Env for child processes — always PMRA tag, never deleted qwen3.5:4b."""
    model = _resolve_ollama_chat_model_for_prewarm()
    env = os.environ.copy()
    for key in (
        "OLLAMA_MODEL",
        "HSM_AGENT_CHAT_MODEL",
        "HSM_QWEN3_OLLAMA_CHAT",
        "DEFAULT_LLM_MODEL",
    ):
        env[key] = model
    return env


def _apply_ollama_chat_model_env() -> str:
    env = _ollama_chat_model_env()
    for key in (
        "OLLAMA_MODEL",
        "HSM_AGENT_CHAT_MODEL",
        "HSM_QWEN3_OLLAMA_CHAT",
        "DEFAULT_LLM_MODEL",
    ):
        os.environ[key] = env[key]
    return env["OLLAMA_MODEL"]


def _ollama_prewarm_between_eval_tasks() -> None:
    script = Path(__file__).resolve().parent.parent / "ollama-prewarm.sh"
    if not script.is_file():
        return
    print("  [prewarm] Ollama between tasks…", flush=True)
    import subprocess

    subprocess.run(
        ["bash", str(script)],
        check=False,
        cwd=str(script.parent.parent),
        env=_ollama_chat_model_env(),
    )


# Map meta-harness labels → console skill slugs for intel prefix assembly.
META_HARNESS_LABEL_SKILL: dict[str, str] = {
    "eng_repo_intel": "repo-intel",
    "eng_validate_delivery": "validate-delivery",
    "eng_review": "orchestrate-review",
    "research_harness_papers": "orchestrate-review",
    "coord_priorities": "orchestrate-review",
    "qa_validate": "validate-delivery",
    "stigmergic_recall": "orchestrate-review",
    "eng_perf": "perf-analyzer",
}


async def run_eval_turn(
    company_id: str,
    task: dict,
    candidate_id: str,
    turn_idx: int,
    pack_scoring: Optional[dict] = None,
    api_base: str = "",
) -> dict:
    """Run one eval task, write NDJSON log, return metrics.

    When pack_scoring is provided (from a company eval pack), passes KPI
    args to evaluate_turn.py for post-execution outcome verification.
    """
    out_dir = CANDIDATES_DIR / candidate_id / "results"
    out_dir.mkdir(parents=True, exist_ok=True)
    out_path = out_dir / f"{task['label']}.ndjson"

    eval_script = Path(__file__).parent / "evaluate_turn.py"

    cmd = [
        sys.executable, str(eval_script),
        "--company-id", company_id,
        "--persona", task["persona"],
        "--prompt", task["prompt"],
        "--out", str(out_path),
    ]

    # Pass KPI args when the task came from a company eval pack
    scorer = task.get("scorer", "")
    kpis = task.get("kpis") or {}
    safety = task.get("safety") or {}
    if scorer and (kpis or safety) and pack_scoring:
        cmd += [
            "--pack-task", json.dumps({"scorer": scorer, "kpis": kpis, "safety": safety}),
            "--api-base", api_base or HSM_BASE,
            "--process-weight", str(pack_scoring.get("process_weight", 0.35)),
            "--kpi-weight", str(pack_scoring.get("kpi_weight", 0.65)),
        ]

    if turn_idx > 0 and _ollama_prewarm_between_tasks():
        _ollama_prewarm_between_eval_tasks()

    print(f"  [{turn_idx+1:02d}] {task['label']} ({task['persona']})…", end=" ", flush=True)
    t0 = time.monotonic()

    env = _ollama_chat_model_env()
    env["HSM_META_HARNESS_SKILL_SLUG"] = META_HARNESS_LABEL_SKILL.get(
        task["label"], "repo-intel"
    )
    proc = await asyncio.create_subprocess_exec(
        *cmd,
        stdout=asyncio.subprocess.PIPE,
        stderr=asyncio.subprocess.PIPE,
        env=env,
    )
    stdout, stderr = await proc.communicate()
    elapsed = time.monotonic() - t0

    if proc.returncode != 0:
        print(f"❌ ({elapsed:.1f}s)")
        if stderr:
            print(f"     stderr: {stderr.decode()[:300]}", flush=True)
        return {
            "label": task["label"],
            "persona": task["persona"],
            "error": True,
            "score": 0.0,
            "latency_s": elapsed,
        }

    try:
        # evaluate_turn.py prints a single JSON object to stdout (possibly pretty-printed)
        raw = stdout.decode().strip()
        metrics = json.loads(raw)
    except (json.JSONDecodeError, IndexError, ValueError):
        # Fallback: try to extract last {...} block
        try:
            start = raw.rfind("{")
            end = raw.rfind("}") + 1
            metrics = json.loads(raw[start:end]) if start >= 0 and end > start else {"score": 0.0, "error": True}
        except Exception:
            metrics = {"score": 0.0, "error": True}

    if not isinstance(metrics, dict):
        metrics = {"score": 0.0, "error": True}
    metrics["label"] = task["label"]
    metrics["persona"] = task["persona"]

    score = metrics.get("score", 0.0)
    fin = "✅" if metrics.get("finalized") else "⚠️"
    bs = metrics.get("belief_state")
    if not isinstance(bs, dict):
        bs = {}
    ts = bs.get("task_success")
    if not isinstance(ts, dict):
        ts = {}
    p_mean = ts.get("posterior_mean")
    belief_s = f" belief={p_mean:.2f}" if isinstance(p_mean, (int, float)) else ""
    print(
        f"{fin} score={score:.2f} latency={metrics.get('latency_s',0):.1f}s "
        f"tools={metrics.get('tool_calls',0)}{belief_s}",
        flush=True,
    )

    return metrics

# ── Aggregate scoring ─────────────────────────────────────────────────────────

def aggregate(results: list[dict]) -> dict:
    scores = [r.get("score", 0.0) for r in results]
    finalized = [r.get("finalized", False) for r in results]
    latencies = [r.get("latency_s", 0.0) for r in results]
    tool_counts = [r.get("tool_calls", 0) for r in results]
    errors = [r.get("error", False) for r in results]

    # Token economics
    usages = [r.get("usage", {}) for r in results]
    total_prompt = sum(u.get("prompt_tokens", 0) for u in usages)
    total_completion = sum(u.get("completion_tokens", 0) for u in usages)
    total_llm_calls = sum(u.get("llm_calls", 0) for u in usages)

    n = len(results) or 1
    judge_rows = [r["judge_provenance"].get("telemetry", {}) for r in results if r.get("judge_provenance")]
    def measured(value):
        return isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(value) and value >= 0
    costs = [row.get("cost_usd") for row in judge_rows]
    tokens = [(row.get("usage") or {}).get("total_tokens") for row in judge_rows]
    latencies_judge = [row.get("latency_s") for row in judge_rows]
    judge_economics = {
        "receipts": len(judge_rows),
        "call_count": sum(row.get("call_count", 0) for row in judge_rows),
        "total_cost_usd": sum(costs) if all(measured(x) for x in costs) else None,
        "known_cost_usd": sum(x for x in costs if measured(x)),
        "unknown_cost_count": sum(not measured(x) for x in costs),
        "total_tokens": sum(tokens) if all(measured(x) for x in tokens) else None,
        "unknown_usage_count": sum(not measured(x) for x in tokens),
        "latency_s": sum(latencies_judge) if all(measured(x) for x in latencies_judge) else None,
    }
    return {
        "n":                n,
        "mean_score":       round(sum(scores) / n, 3),
        "finalize_rate":    round(sum(finalized) / n, 3),
        "error_rate":       round(sum(errors) / n, 3),
        "mean_latency_s":   round(sum(latencies) / n, 2),
        "mean_tool_calls":  round(sum(tool_counts) / n, 2),
        "scores":           scores,
        # This is additional evaluation overhead, kept distinct from the
        # agent's task latency/tokens. An incomplete receipt never means free.
        "judge_economics": judge_economics,
        # Token economics (Pareto frontier cost axis)
        "token_usage": {
            "total_prompt_tokens":     total_prompt,
            "total_completion_tokens": total_completion,
            "total_tokens":            total_prompt + total_completion,
            "total_llm_calls":         total_llm_calls,
            "mean_tokens_per_task":    round((total_prompt + total_completion) / n, 0),
        },
    }

# ── Proposer context ─────────────────────────────────────────────────────────

def build_proposer_context(candidate_id: str, agg: dict, results: list[dict]) -> str:
    """Render the text block Claude reads as proposer to produce the next harness edit."""
    weak = [r for r in results if r.get("score", 1.0) < 0.5]
    weak_summary = "\n".join(
        f"  - {r['label']} ({r['persona']}): score={r.get('score',0):.2f} "
        f"finalized={r.get('finalized')} tools={r.get('tool_calls',0)} err={r.get('error')}"
        for r in weak
    ) or "  (none)"

    # ── Failure taxonomy section ─────────────────────────────────────────────
    taxonomy_section = ""
    classified = [r for r in results if "failure_classification" in r]
    if classified:
        from failure_taxonomy import FailureType
        type_counts: dict[str, list[str]] = {}
        for r in classified:
            fc = r["failure_classification"]
            ft = fc.get("failure_type", "UNKNOWN")
            if ft == "PASS":
                continue
            type_counts.setdefault(ft, []).append(
                f"{r.get('label','')} ({r.get('persona','')})"
            )

        if type_counts:
            lines = ["Failure taxonomy (why scores are low):"]
            for ft, tasks in sorted(type_counts.items(), key=lambda x: -len(x[1])):
                fc_example = next(
                    (r["failure_classification"] for r in classified
                     if r["failure_classification"].get("failure_type") == ft),
                    {}
                )
                intervention = fc_example.get("intervention", "unknown")
                suggestion = fc_example.get("suggestion", "")
                lines.append(f"  {ft} ({len(tasks)} tasks) → intervention: {intervention}")
                for t in tasks[:3]:
                    lines.append(f"    • {t}")
                if len(tasks) > 3:
                    lines.append(f"    • …and {len(tasks)-3} more")
                if suggestion:
                    lines.append(f"    FIX: {suggestion}")
            taxonomy_section = "\n".join(lines)

    harness_excerpt = read_harness_excerpt()

    return f"""
=== Meta-Harness Proposer Context — Candidate {candidate_id} ===

Aggregate metrics:
  mean_score:     {agg['mean_score']}
  finalize_rate:  {agg['finalize_rate']}   ← fraction of turns where finalize_response fired
  error_rate:     {agg['error_rate']}
  mean_latency_s: {agg['mean_latency_s']}
  mean_tool_calls:{agg['mean_tool_calls']}
  tokens_total:   {agg.get('token_usage', {}).get('total_tokens', 'N/A')}
  tokens_per_task:{agg.get('token_usage', {}).get('mean_tokens_per_task', 'N/A')}
  llm_calls:      {agg.get('token_usage', {}).get('total_llm_calls', 'N/A')}

{taxonomy_section}

Weak turns (score < 0.5):
{weak_summary}

Per-turn breakdown:
{json.dumps(results, indent=2)}

Current harness code excerpts:
{harness_excerpt}

=== Task for proposer (Claude Code) ===

Based on the above metrics and harness code, propose ONE targeted edit to improve the harness.
Focus on the highest-impact lever first:
  1. System prompt / persona framing  → edit `buildSystemPrompt()` or `workerCompanionSystemPrompt()`
  2. Context injection                → edit `buildCompactedContextBundle()` parameters
  3. Skill detection sensitivity      → edit `detectSkillDispatch()` patterns
  4. Loop guard / finalize trigger    → edit max_iterations or finalize_response criteria in Rust

Constraints:
  - Change ONE thing at a time
  - Edits to .ts files take effect immediately (no rebuild)
  - Edits to .rs files require `cargo build --bin hsm_console` in the worktree
  - State your hypothesis before making the edit
  - State the expected metric improvement

Write the edit now.
"""

# ── Evolution log ─────────────────────────────────────────────────────────────

def log_candidate(candidate_id: str, agg: dict, harness_desc: str):
    entry = {
        "candidate_id": candidate_id,
        "timestamp": datetime.now(timezone.utc).isoformat(),
        "aggregate": agg,
        "harness_desc": harness_desc,
    }
    with open(EVOLUTION_LOG, "a") as f:
        f.write(json.dumps(entry) + "\n")

def load_frontier() -> list[dict]:
    if FRONTIER_FILE.exists():
        return json.loads(FRONTIER_FILE.read_text())
    return []

def update_frontier(candidate_id: str, agg: dict):
    token_usage = agg.get("token_usage", {})
    frontier = load_frontier()
    frontier.append({
        "candidate_id": candidate_id,
        "mean_score": agg["mean_score"],
        "finalize_rate": agg["finalize_rate"],
        "mean_latency_s": agg["mean_latency_s"],
        "mean_tool_calls": agg["mean_tool_calls"],
        "total_tokens": token_usage.get("total_tokens", 0),
        "mean_tokens_per_task": token_usage.get("mean_tokens_per_task", 0),
    })
    # Keep Pareto-optimal: dominated entries removed
    # (higher score AND lower latency AND lower cost)
    pareto = []
    for c in frontier:
        dominated = any(
            o["mean_score"] >= c["mean_score"]
            and o["mean_latency_s"] <= c["mean_latency_s"]
            and o.get("total_tokens", float("inf")) <= c.get("total_tokens", float("inf"))
            and o["candidate_id"] != c["candidate_id"]
            for o in frontier
        )
        if not dominated:
            pareto.append(c)
    FRONTIER_FILE.write_text(json.dumps(pareto, indent=2))

    # Async frontier persistence is handled by caller (persist_frontier)
    return pareto


def _try_apply_overlay_from_filled(candidate_dir: Path, task_id: str) -> None:
    """M4: push latest filled delta onto a task harness overlay when configured."""
    refiner_dir = candidate_dir / "refiner"
    script = Path(__file__).parent / "company_os_overlay_from_delta.py"
    if not script.is_file():
        print("[overlay] skipped: missing company_os_overlay_from_delta.py", file=sys.stderr)
        return
    cmd = [
        sys.executable,
        str(script),
        "--task-id",
        task_id,
        "--refiner-dir",
        str(refiner_dir),
    ]
    proc = subprocess.run(cmd, cwd=str(REPO_ROOT), capture_output=True, text=True)
    if proc.returncode != 0:
        print(f"[overlay] apply failed: {proc.stderr.strip() or proc.stdout.strip()}", file=sys.stderr)
        return
    print(f"[overlay] applied to task {task_id}")
    if proc.stdout.strip():
        print(proc.stdout.strip()[:400])


def emit_company_os_refiner_artifacts(candidate_dir: Path) -> None:
    """Write Company OS Continual Harness-style trace + review-only delta artifacts."""
    script = Path(__file__).parent / "company_os_refiner_pass.py"
    if not script.is_file():
        print(f"[refiner] skipped: missing {script}", file=sys.stderr)
        return
    out_dir = candidate_dir / "refiner"
    cmd = [
        sys.executable,
        str(script),
        str(candidate_dir),
        "--out-dir",
        str(out_dir),
        "--W",
        os.environ.get("HSM_COMPANY_OS_REFINER_W", "0"),
        "--F",
        os.environ.get("HSM_COMPANY_OS_REFINER_F", "1"),
    ]
    proc = subprocess.run(cmd, cwd=str(REPO_ROOT), capture_output=True, text=True)
    if proc.returncode != 0:
        print(f"[refiner] failed: {proc.stderr.strip()}", file=sys.stderr)
        return
    paths = [line.strip() for line in proc.stdout.splitlines() if line.strip()]
    if paths:
        print("[refiner] artifacts:")
        for path in paths:
            print(f"  {path}")

# ── Main ──────────────────────────────────────────────────────────────────────

async def run_iteration(
    company_id: str,
    candidate_id: str,
    tasks: list[dict],
    pack_scoring: Optional[dict] = None,
    api_base: str = "",
    parallel_eval: int = 1,
    apply_overlay_task_id: str = "",
) -> dict:
    print(f"\n{'='*60}")
    print(f"Evaluating candidate: {candidate_id}")
    print(f"Tasks: {len(tasks)}")
    if parallel_eval > 1:
        print(f"FlashEvolve eval: max_concurrency={parallel_eval} (pool_version={candidate_id})")
    if pack_scoring:
        print(f"KPI scoring: process={pack_scoring['process_weight']} kpi={pack_scoring['kpi_weight']}")
    print(f"{'='*60}")

    # Snapshot current harness
    cand_dir = CANDIDATES_DIR / candidate_id
    cand_dir.mkdir(parents=True, exist_ok=True)
    snapshot_harness(cand_dir)

    # Inter-task pause: allow the free-tier OpenRouter model rate-limit window to recover.
    # Free-tier models (`:free` suffix) have ~20 req/min. A single tool-use turn can burn
    # 3-5 LLM calls internally, so we need ~15-20s between tasks for the window to refill.
    # HSM_META_HARNESS_INTER_TASK_DELAY_S: set explicitly, or auto-detect from model suffix.
    explicit_delay = os.environ.get("HSM_META_HARNESS_INTER_TASK_DELAY_S", "").strip()
    if explicit_delay:
        inter_task_delay = float(explicit_delay)
    else:
        # Auto-detect: if the agent chat model is a :free model, use 20s; otherwise 8s
        model = os.environ.get("HSM_AGENT_CHAT_MODEL", "")
        inter_task_delay = 20.0 if ":free" in model else 8.0

    from flash_evolve_eval import run_eval_tasks_bounded

    if parallel_eval > 1:
        inter_task_delay = 0.0

    async def _run_turn(i: int, task: dict) -> dict:
        return await run_eval_turn(
            company_id,
            task,
            candidate_id,
            i,
            pack_scoring=pack_scoring,
            api_base=api_base or HSM_BASE,
        )

    results = await run_eval_tasks_bounded(
        tasks,
        run_turn=_run_turn,
        max_concurrency=max(1, parallel_eval),
        inter_task_delay_s=inter_task_delay,
        pool_version=candidate_id,
    )

    # Write results summary
    (cand_dir / "results.json").write_text(json.dumps(results, indent=2))

    agg = aggregate(results)
    (cand_dir / "summary.json").write_text(json.dumps(agg, indent=2))
    emit_company_os_refiner_artifacts(cand_dir)

    if apply_overlay_task_id.strip():
        _try_apply_overlay_from_filled(cand_dir, apply_overlay_task_id.strip())

    # ── Failure taxonomy: aggregate classifications ──────────────────────────
    from failure_taxonomy import classify_eval_run, FailureType
    taxonomy_inputs = []
    for r in results:
        if "failure_classification" in r:
            # Already classified inline by evaluate_turn
            taxonomy_inputs.append({
                "metrics": r,
                "kpi_score": r.get("kpi_score", r.get("score", 0.0)),
                "scorer": r.get("scorer", ""),
                "kpis": r.get("kpis", {}),
                "ndjson_lines": [],  # Already classified, skip re-parse
                "label": r.get("label", ""),
                "persona": r.get("persona", ""),
            })

    taxonomy_summary = None
    if taxonomy_inputs:
        taxonomy_summary = classify_eval_run(taxonomy_inputs, threshold=0.7)
        (cand_dir / "failure_taxonomy.json").write_text(
            json.dumps(taxonomy_summary, indent=2)
        )

    print(f"\n--- Summary: candidate {candidate_id} ---")
    print(f"  mean_score:     {agg['mean_score']}")
    print(f"  finalize_rate:  {agg['finalize_rate']}")
    print(f"  error_rate:     {agg['error_rate']}")
    print(f"  mean_latency_s: {agg['mean_latency_s']}")
    print(f"  mean_tool_calls:{agg['mean_tool_calls']}")
    tu = agg.get("token_usage", {})
    if tu.get("total_tokens", 0) > 0:
        print(f"  tokens_total:   {tu['total_tokens']} ({tu['total_llm_calls']} LLM calls)")
        print(f"  tokens/task:    {tu['mean_tokens_per_task']:.0f}")

    if taxonomy_summary:
        dominant = taxonomy_summary["dominant_failure"]
        print(f"\n  [taxonomy] Dominant failure: {dominant}")
        for item in taxonomy_summary.get("intervention_priority", [])[:3]:
            print(f"    → {item['intervention']}: {item['affected_tasks']} tasks")

    # Persist to Supabase (no-op if not configured)
    try:
        from persist import persist_eval_run
        await persist_eval_run(
            candidate_id=candidate_id,
            company_id=company_id,
            agg=agg,
            results=results,
            taxonomy=taxonomy_summary,
            generation=0,  # overridden by caller when in iteration loop
        )
    except Exception as e:
        # Never fail the harness because of persistence
        print(f"  [persist] Skipped: {e}", file=sys.stderr)

    return {"agg": agg, "results": results, "taxonomy": taxonomy_summary}


async def main():
    _apply_ollama_chat_model_env()
    ap = argparse.ArgumentParser(description="Meta-Harness for Company OS agent-chat")
    ap.add_argument("--company-id", type=validate_company_id, default="0b1aeb33-4f4e-4c70-8d83-a66d087e24c5",
                    help="Company OS company ID (default: agentsys-engineering)")
    ap.add_argument("--iterations", type=int, default=1,
                    help="Number of propose+evaluate cycles")
    ap.add_argument("--single-turn", action="store_true",
                    help="Smoke test: run only the first eval task")
    ap.add_argument(
        "--paper-smoke",
        action="store_true",
        help=f"Run the 3-task paper-aligned search set: {', '.join(PAPER_ALIGNED_SMOKE_LABELS)} (tool + synthesis + memory recall; Lee et al. 2026 harness dimensions)",
    )
    ap.add_argument(
        "--gepa-smoke",
        action="store_true",
        help=(
            f"Run GEPA-evolved prompts for failing tasks: {', '.join(GEPA_SMOKE_LABELS)} "
            f"(loads {DEFAULT_GEPA_OVERRIDES_PATH.relative_to(REPO_ROOT)})"
        ),
    )
    ap.add_argument("--tasks", type=int, default=len(EVAL_TASKS),
                    help=f"Number of eval tasks to run from the start of EVAL_TASKS (max {len(EVAL_TASKS)}; ignored if --paper-smoke or --gepa-smoke)")
    ap.add_argument("--candidate-id", type=validate_candidate_id, default="",
                    help="Override candidate ID (default: auto-generated)")
    ap.add_argument("--min-mean-score", type=float, default=-1.0,
                    help="If >= 0, exit with status 1 when the last iteration's mean_score is below this")
    ap.add_argument("--min-finalize-rate", type=float, default=-1.0,
                    help="If >= 0, exit with status 1 when the last iteration's finalize_rate is below this")
    # ── Company eval pack ─────────────────────────────────────────────────────
    ap.add_argument(
        "--pack",
        default="",
        metavar="PACK.yaml",
        help=(
            "Path to a company eval pack YAML. When provided, loads tasks and "
            "KPI definitions from the pack instead of the built-in EVAL_TASKS. "
            "company-id and min-mean-score from the pack override CLI defaults "
            "unless explicitly set on the command line."
        ),
    )
    # ── GEPA auto-proposer ───────────────────────────────────────────────────
    ap.add_argument(
        "--auto-propose",
        action="store_true",
        help=(
            "Enable GEPA-style automated proposer. Between iterations, the proposer "
            "reads the failure taxonomy, generates a mutation (via LLM or templates), "
            "applies it to the harness, and re-evaluates. No manual intervention needed. "
            "Requires --iterations > 1 to be useful."
        ),
    )
    ap.add_argument(
        "--parallel-eval",
        type=int,
        default=int(os.environ.get("HSM_META_HARNESS_PARALLEL_EVAL", "1") or "1"),
        metavar="N",
        help=(
            "FlashEvolve slice: run up to N eval turns concurrently (default 1 = serial). "
            "Env: HSM_META_HARNESS_PARALLEL_EVAL."
        ),
    )
    ap.add_argument(
        "--apply-overlay-task-id",
        default=os.environ.get("HSM_COMPANY_OS_OVERLAY_TASK_ID", "").strip(),
        metavar="UUID",
        help=(
            "After refiner artifacts, apply latest *.filled.json to this task's harness "
            "overlay (M4). Env: HSM_COMPANY_OS_OVERLAY_TASK_ID."
        ),
    )
    args = ap.parse_args()

    from preflight_ollama import preflight_ollama
    from preflight_stack import preflight_stack

    preflight_ollama(REPO_ROOT)
    if os.environ.get("HSM_EVAL_CACHE_READ_ONLY", "").strip() not in ("1", "true", "yes"):
        preflight_stack()

    # ── Load company eval pack (if provided) ──────────────────────────────────
    pack = None
    pack_scoring: dict | None = None
    api_base = HSM_BASE

    if args.pack:
        sys.path.insert(0, str(Path(__file__).parent))
        from pack_loader import load_pack, pack_to_eval_tasks
        try:
            pack = load_pack(args.pack)
        except (FileNotFoundError, ValueError, EnvironmentError) as e:
            print(f"error loading eval pack: {e}", file=sys.stderr)
            sys.exit(1)

        # Pack overrides defaults when CLI wasn't explicitly changed
        company_id_from_pack = pack["company"]["id"]
        api_base = pack["company"].get("api_base", HSM_BASE).rstrip("/")
        pack_scoring = pack["scoring"]

        # Override company-id from pack (user can still override with explicit --company-id)
        if args.company_id == "0b1aeb33-4f4e-4c70-8d83-a66d087e24c5":
            company_id = company_id_from_pack
        else:
            company_id = args.company_id

        # Override quality gate from pack when not explicitly set
        if args.min_mean_score < 0 and pack_scoring["min_mean_score"] >= 0:
            args.min_mean_score = pack_scoring["min_mean_score"]

        tasks_raw = pack_to_eval_tasks(pack)
        tasks = tasks_raw[:1] if args.single_turn else tasks_raw
        print(f"Loaded eval pack: {pack['company']['name']}  ({len(tasks)} tasks)")
    else:
        company_id = args.company_id
        if args.paper_smoke and args.gepa_smoke:
            print("warning: --gepa-smoke overrides --paper-smoke", file=sys.stderr)
        if (args.paper_smoke or args.gepa_smoke) and args.single_turn:
            print("warning: smoke flags override --single-turn", file=sys.stderr)
        tasks = select_eval_tasks(args)

    print(f"Meta-Harness — Company OS agent-chat")
    print(f"Company:    {company_id}")
    print(f"Iterations: {args.iterations}")
    print(f"Tasks/iter: {len(tasks)}  ({', '.join(t['label'] for t in tasks)})")
    print(f"Data root:  {META_HARNESS_ROOT}  ({META_HARNESS_ROOT_SOURCE})")
    print(f"Logs:       {LOGS_DIR}")
    print(f"Candidates: {CANDIDATES_DIR}")

    last_agg = None
    prev_agg = None
    last_proposal = None
    for iteration in range(args.iterations):
        candidate_id = args.candidate_id or f"iter{iteration:02d}_{datetime.now(timezone.utc).strftime('%H%M%S')}"

        data = await run_iteration(
            company_id,
            candidate_id,
            tasks,
            pack_scoring=pack_scoring,
            api_base=api_base,
            parallel_eval=max(1, args.parallel_eval),
            apply_overlay_task_id=args.apply_overlay_task_id,
        )
        agg = data["agg"]
        results = data["results"]

        # GEPA continuous learning: if score improved from last iteration, store the pattern
        if prev_agg and last_proposal and agg["mean_score"] > prev_agg["mean_score"]:
            from proposer import store_pattern
            for m in last_proposal.mutations:
                store_pattern(m, prev_agg["mean_score"], agg["mean_score"])
            print(f"  [learning] Pattern stored! Score: {prev_agg['mean_score']:.3f} → {agg['mean_score']:.3f} (+{agg['mean_score'] - prev_agg['mean_score']:.3f})")

        prev_agg = agg
        last_agg = agg

        log_candidate(candidate_id, agg, "current harness")
        pareto = update_frontier(candidate_id, agg)

        # Persist frontier to Supabase (no-op if not configured)
        try:
            from persist import persist_frontier
            await persist_frontier(company_id, pareto)
        except Exception:
            pass  # Never block the harness

        print(f"\nPareto frontier ({len(pareto)} candidates):")
        for p in pareto:
            tok = p.get('total_tokens', 0)
            tok_str = f" tokens={tok}" if tok else ""
            print(f"  {p['candidate_id']}: score={p['mean_score']} latency={p['mean_latency_s']}s{tok_str}")

        if iteration < args.iterations - 1:
            # Emit proposer context
            ctx = build_proposer_context(candidate_id, agg, results)
            proposer_file = CANDIDATES_DIR / candidate_id / "proposer_context.md"
            proposer_file.write_text(ctx)

            if args.auto_propose:
                # GEPA auto-proposer: generate mutation from taxonomy → apply → next iteration
                from proposer import auto_propose_and_apply
                proposal = await auto_propose_and_apply(
                    candidate_dir=CANDIDATES_DIR / candidate_id,
                    harness_dir=HARNESS_ROOT,
                    generation=iteration,
                )
                if proposal:
                    last_proposal = proposal
                    print(f"\n[proposer] Auto-applied: {proposal.mutations[0].description}")
                    print(f"[proposer] Hypothesis: {proposal.expected_improvement}")
                    # Brief pause for rate limit recovery before next eval
                    model = os.environ.get("HSM_AGENT_CHAT_MODEL", "")
                    pause = 30 if ":free" in model else 10
                    print(f"[proposer] Waiting {pause}s before next iteration…")
                    await asyncio.sleep(pause)
                else:
                    print("[proposer] No mutation generated — stopping early.")
                    break
            else:
                # Manual mode: human reads context and edits
                print(f"\n[proposer] Context written to: {proposer_file}")
                print("[proposer] Read it, make harness edits, then the next iteration will evaluate.")
                print(ctx)
                input("\n[meta-harness] Press ENTER after making harness edits to run next iteration…")

    print("\n✅ Meta-Harness run complete.")
    print(f"Evolution log: {EVOLUTION_LOG}")
    print(f"Frontier: {FRONTIER_FILE}")

    if last_agg is not None:
        if args.min_mean_score >= 0.0 and last_agg["mean_score"] < args.min_mean_score:
            print(
                f"\n❌ Quality gate: mean_score {last_agg['mean_score']:.3f} < {args.min_mean_score}",
                file=sys.stderr,
            )
            sys.exit(1)
        if args.min_finalize_rate >= 0.0 and last_agg["finalize_rate"] < args.min_finalize_rate:
            print(
                f"\n❌ Quality gate: finalize_rate {last_agg['finalize_rate']:.3f} < {args.min_finalize_rate}",
                file=sys.stderr,
            )
            sys.exit(1)


if __name__ == "__main__":
    asyncio.run(main())
