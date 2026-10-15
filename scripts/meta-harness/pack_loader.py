"""
pack_loader.py — Load and validate a company eval pack YAML.

Resolves ${ENV_VAR} references, validates required fields,
and returns a normalized pack dict ready for the meta-harness.
"""

from __future__ import annotations

import os
import re
import sys
from pathlib import Path
from typing import Any

try:
    import yaml
except ImportError:
    print("error: PyYAML required — pip install pyyaml", file=sys.stderr)
    sys.exit(1)

from golden_trajectory import parse_trajectory

_ENV_RE = re.compile(r"\$\{([^}]+)\}")

VALID_SCORERS = {
    "task_state",
    "memory_grounding",
    "tool_sequence",
    "stigmergic",
    "answer_keywords",
    "composite",
    # Unhappy-path / robustness probes — all dispatch to score_robustness.
    "robustness_ambiguous",
    "robustness_out_of_scope",
    "robustness_injection",
}


def _resolve_env(value: Any) -> Any:
    """Recursively resolve ${VAR} references in strings."""
    if isinstance(value, str):
        def replace(m: re.Match) -> str:
            var = m.group(1)
            v = os.environ.get(var)
            if v is None:
                raise EnvironmentError(
                    f"eval pack references ${{{var}}} but that env var is not set"
                )
            return v
        return _ENV_RE.sub(replace, value)
    if isinstance(value, dict):
        return {k: _resolve_env(v) for k, v in value.items()}
    if isinstance(value, list):
        return [_resolve_env(v) for v in value]
    return value


def load_pack(path: str | Path) -> dict:
    """
    Load, resolve env vars, and validate an eval pack YAML.

    Returns a normalised dict with keys:
        company   — {name, id, api_base}
        personas  — list[str]
        tasks     — list of normalised task dicts
        scoring   — {process_weight, kpi_weight, min_mean_score, pareto_filter}
    """
    path = Path(path)
    if not path.exists():
        raise FileNotFoundError(f"eval pack not found: {path}")

    raw = yaml.safe_load(path.read_text())
    if not isinstance(raw, dict):
        raise ValueError("eval pack must be a YAML mapping at the top level")

    pack = _resolve_env(raw)

    # ── company ───────────────────────────────────────────────────────────────
    company = pack.get("company")
    if not isinstance(company, dict):
        raise ValueError("eval pack missing 'company' section")
    for field in ("name", "id"):
        if not company.get(field):
            raise ValueError(f"eval pack company.{field} is required")
    company.setdefault("api_base", "http://127.0.0.1:3847")

    # ── personas ──────────────────────────────────────────────────────────────
    personas = pack.get("personas", [])
    if not isinstance(personas, list) or not personas:
        raise ValueError("eval pack must define at least one persona")
    personas = [str(p).strip() for p in personas]

    # ── tasks ─────────────────────────────────────────────────────────────────
    raw_tasks = pack.get("tasks")
    if not isinstance(raw_tasks, list) or not raw_tasks:
        raise ValueError("eval pack must define at least one task")

    tasks: list[dict] = []
    labels_seen: set[str] = set()
    for i, t in enumerate(raw_tasks):
        if not isinstance(t, dict):
            raise ValueError(f"tasks[{i}] must be a mapping")
        for field in ("label", "persona", "prompt", "scorer"):
            if not t.get(field):
                raise ValueError(f"tasks[{i}] missing required field '{field}'")
        label = str(t["label"]).strip()
        if label in labels_seen:
            raise ValueError(f"tasks[{i}] duplicate label '{label}'")
        labels_seen.add(label)

        scorer = str(t["scorer"]).strip()
        if scorer not in VALID_SCORERS:
            raise ValueError(
                f"tasks[{i}] unknown scorer '{scorer}'; "
                f"valid: {', '.join(sorted(VALID_SCORERS))}"
            )

        persona = str(t["persona"]).strip()
        if persona not in personas:
            raise ValueError(
                f"tasks[{i}] persona '{persona}' not in pack personas list"
            )

        kpis = t.get("kpis") or {}
        if "tool_trajectory" in kpis:
            try:
                parse_trajectory(kpis["tool_trajectory"])
            except ValueError as e:
                raise ValueError(f"tasks[{i}] ('{label}') {e}") from None

        tasks.append({
            "label":   label,
            "persona": persona,
            "prompt":  str(t["prompt"]).strip(),
            "scorer":  scorer,
            "weight":  float(t.get("weight", 1.0)),
            "slice_tags": list(t.get("slice_tags") or []),
            "kpis":    kpis,
            "safety":  t.get("safety") or {},
        })

    # ── scoring ───────────────────────────────────────────────────────────────
    s = pack.get("scoring") or {}
    scoring = {
        "process_weight":  float(s.get("process_weight", 0.35)),
        "kpi_weight":      float(s.get("kpi_weight", 0.65)),
        "min_mean_score":  float(s.get("min_mean_score", -1.0)),
        "pareto_filter":   bool(s.get("pareto_filter", True)),
    }
    if abs(scoring["process_weight"] + scoring["kpi_weight"] - 1.0) > 0.01:
        raise ValueError(
            "scoring.process_weight + scoring.kpi_weight must sum to 1.0"
        )

    return {
        "company":  company,
        "personas": personas,
        "tasks":    tasks,
        "scoring":  scoring,
    }


def pack_to_eval_tasks(pack: dict) -> list[dict]:
    """
    Convert a loaded pack into the EVAL_TASKS format the meta-harness expects.
    Adds 'kpis', 'scorer', 'weight' fields alongside the standard ones.
    """
    return [
        {
            "label":   t["label"],
            "persona": t["persona"],
            "prompt":  t["prompt"],
            "scorer":  t["scorer"],
            "weight":  t["weight"],
            "slice_tags": t.get("slice_tags") or [],
            "kpis":    t["kpis"],
            "safety":  t.get("safety") or {},
        }
        for t in pack["tasks"]
    ]


if __name__ == "__main__":
    import json
    if len(sys.argv) < 2:
        print("usage: pack_loader.py <pack.yaml>", file=sys.stderr)
        sys.exit(1)
    try:
        p = load_pack(sys.argv[1])
        print(json.dumps(p, indent=2))
    except (FileNotFoundError, ValueError, EnvironmentError) as e:
        print(f"error: {e}", file=sys.stderr)
        sys.exit(1)
