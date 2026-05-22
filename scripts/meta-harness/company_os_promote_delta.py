#!/usr/bin/env python3
"""
Promotion gate for harness policy candidates (Continual Harness M3).

Validates before/after metrics (finalize_rate regression guard), writes a
promotion ledger JSON under the candidate directory, and optionally appends a
Company OS governance event via the authenticated company API.
"""

from __future__ import annotations

import argparse
import json
import os
import sys
import urllib.error
import urllib.request
from datetime import datetime, timezone
from pathlib import Path
from typing import Any


def read_json(path: Path) -> Any:
    with path.open(encoding="utf-8") as f:
        return json.load(f)


def finalize_rate(obj: dict[str, Any]) -> float | None:
    v = obj.get("finalize_rate")
    if isinstance(v, (int, float)):
        return float(v)
    return None


def _console_base() -> str:
    return (os.environ.get("HSM_CONSOLE_URL") or os.environ.get("HSM_URL") or "http://127.0.0.1:3847").rstrip("/")


def _bearer() -> str:
    return (
        os.environ.get("HSM_COMPANY_API_BEARER")
        or os.environ.get("HSM_COMPANY_API_BEARER_TOKEN")
        or os.environ.get("HSM_COMPANY_API_TOKEN")
        or ""
    ).strip()


def post_governance_event(*, company_id: str, body: dict[str, Any]) -> tuple[int, str]:
    token = _bearer()
    if not token:
        raise RuntimeError("HSM_COMPANY_API_BEARER required for --post-governance")
    url = f"{_console_base()}/api/company/companies/{company_id}/governance/events"
    data = json.dumps(body).encode("utf-8")
    req = urllib.request.Request(
        url,
        data=data,
        method="POST",
        headers={"Content-Type": "application/json", "Authorization": f"Bearer {token}"},
    )
    try:
        with urllib.request.urlopen(req, timeout=30) as resp:
            return resp.status, resp.read().decode("utf-8")
    except urllib.error.HTTPError as exc:
        return exc.code, exc.read().decode("utf-8", errors="replace")


def validate_metrics_pair(
    before: dict[str, Any], after: dict[str, Any], *, allow_regression: bool
) -> None:
    b = finalize_rate(before)
    a = finalize_rate(after)
    if b is not None and a is not None and a < b and not allow_regression:
        raise ValueError(
            f"after finalize_rate lower than before ({a} < {b}); pass --allow-regression to override"
        )

def _first_nonempty(*values):
    for v in values:
        if v is None:
            continue
        s = str(v).strip()
        if s:
            return s
    return ""


def validate_promotion_ledger(record, filled):
    """Align file ledger with server promotion_gates (typed artifact + provenance)."""
    promo_id = _first_nonempty(record.get("@id"), record.get("promotion_id"))
    if not promo_id:
        raise ValueError("promotion ledger requires @id or promotion_id")
    trace = _first_nonempty(
        record.get("source_trace_id"),
        record.get("trace_id"),
        record.get("source_run_id"),
        record.get("run_id"),
        filled.get("source_trace_id"),
        filled.get("trace_id"),
        filled.get("source_run_id"),
        filled.get("run_id"),
    )
    if not trace:
        raise ValueError(
            "promotion ledger requires source_trace_id or source_run_id "
            "(in filled delta or via --source-trace-id / --source-run-id)"
        )
    record["@id"] = promo_id
    record.setdefault("schema_version", "1")
    record.setdefault("artifact_kind", "harness_policy_delta")
    if not _first_nonempty(record.get("source_trace_id"), record.get("trace_id")):
        record["source_trace_id"] = trace
    run = _first_nonempty(
        record.get("source_run_id"),
        record.get("run_id"),
        filled.get("source_run_id"),
        filled.get("run_id"),
    )
    if run:
        record.setdefault("source_run_id", run)



def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--candidate-id", default="", help="Logical candidate label (ledger + governance subject)")
    parser.add_argument("--filled-delta", type=Path, help="Path to *.filled.json")
    parser.add_argument("--policy-path", type=Path, help="Applied policy JSON path")
    parser.add_argument("--before-metrics", type=Path, help="JSON file with prior metrics")
    parser.add_argument("--after-metrics", type=Path, help="JSON file with post-apply metrics")
    parser.add_argument(
        "--candidate-dir",
        type=Path,
        default=None,
        help="Override candidate directory (default: filled delta candidate_dir field)",
    )
    parser.add_argument(
        "--approved-by",
        default="",
        help="Operator id or email; required for real promotion (non-dry-run)",
    )
    parser.add_argument(
        "--allow-regression",
        action="store_true",
        help="Allow lower finalize_rate vs before (explicit escape hatch)",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Validate inputs and print the promotion record without writing",
    )
    parser.add_argument(
        "--post-governance",
        action="store_true",
        help="POST harness_policy_promoted to /governance/events (needs --company-id + bearer)",
    )
    parser.add_argument("--company-id", default="", help="Company UUID for governance POST")
    parser.add_argument("--source-trace-id", default="", help="Provenance trace id")
    parser.add_argument("--source-run-id", default="", help="Provenance agent run id")
    args = parser.parse_args()

    missing: list[str] = []
    for label, p in (
        ("--filled-delta", args.filled_delta),
        ("--policy-path", args.policy_path),
        ("--before-metrics", args.before_metrics),
        ("--after-metrics", args.after_metrics),
    ):
        if p is None:
            missing.append(label)
        elif not p.is_file():
            missing.append(f"{label} ({p})")
    if missing:
        print("company_os_promote_delta: missing or invalid: " + ", ".join(missing), file=sys.stderr)
        return 1

    try:
        filled = read_json(args.filled_delta)
        if not isinstance(filled, dict):
            raise ValueError("filled delta must be a JSON object")
        before = read_json(args.before_metrics)
        after = read_json(args.after_metrics)
        if not isinstance(before, dict) or not isinstance(after, dict):
            raise ValueError("metrics files must contain JSON objects")
        validate_metrics_pair(before, after, allow_regression=args.allow_regression)

        cand_dir = args.candidate_dir
        if cand_dir is None:
            raw = filled.get("candidate_dir")
            if not isinstance(raw, str) or not raw.strip():
                raise ValueError("filled delta missing candidate_dir; pass --candidate-dir")
            cand_dir = Path(raw)
        cand_dir = cand_dir.resolve()

        promoted_at = datetime.now(timezone.utc).replace(microsecond=0).isoformat()
        safe_ts = promoted_at.replace(":", "").replace("+00:00", "Z")
        candidate_label = args.candidate_id.strip() or cand_dir.name
        if args.source_trace_id.strip():
            filled = {**filled, "source_trace_id": args.source_trace_id.strip()}
        if args.source_run_id.strip():
            filled = {**filled, "source_run_id": args.source_run_id.strip()}

        record: dict[str, Any] = {
            "@context": "https://permute.ai/hsm-ii/context/v1",
            "@type": "HarnessPromotion",
            "@id": f"urn:hsm:harness-promotion:{candidate_label}:{safe_ts}",
            "kind": "company_os_harness_promotion",
            "schema": "hsm.company_os_harness_promotion.v1",
            "schema_version": "1",
            "artifact_kind": "harness_policy_delta",
            "promoted_at": promoted_at,
            "candidate_id": candidate_label,
            "candidate_dir": str(cand_dir),
            "filled_delta": str(args.filled_delta.resolve()),
            "policy_path": str(args.policy_path.resolve()),
            "before_metrics": before,
            "after_metrics": after,
            "allow_regression": args.allow_regression,
            "source_trace_id": _first_nonempty(
                filled.get("source_trace_id"),
                filled.get("trace_id"),
                args.source_trace_id,
            ),
            "source_run_id": _first_nonempty(
                filled.get("source_run_id"),
                filled.get("run_id"),
                args.source_run_id,
            ),
        }

        if args.dry_run:
            record["kind"] = "company_os_harness_promotion_dry_run"
            try:
                validate_promotion_ledger(record, filled)
            except ValueError as exc:
                print(f"company_os_promote_delta: dry-run gate would fail: {exc}", file=sys.stderr)
                return 2
            print(json.dumps(record, indent=2, ensure_ascii=False))
            return 0

        approver = args.approved_by.strip()
        if not approver:
            print("company_os_promote_delta: --approved-by required for promotion write", file=sys.stderr)
            return 1

        record["approved_by"] = approver
        record["verified_by"] = approver
        validate_promotion_ledger(record, filled)
        promotions_dir = cand_dir / "promotions"
        promotions_dir.mkdir(parents=True, exist_ok=True)
        out_path = promotions_dir / f"promotion_{safe_ts}.json"
        out_path.write_text(json.dumps(record, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
        print(out_path)

        if args.post_governance:
            cid = args.company_id.strip()
            if not cid:
                print("company_os_promote_delta: --company-id required with --post-governance", file=sys.stderr)
                return 1
            subj = args.candidate_id.strip() or out_path.stem
            gov_body = {
                "actor": approver,
                "action": "harness_policy_promoted",
                "subject_type": "harness_candidate",
                "subject_id": subj,
                "payload": {
                    "promotion_path": str(out_path),
                    "policy_path": str(args.policy_path.resolve()),
                    "filled_delta": str(args.filled_delta.resolve()),
                    "finalize_rate_before": finalize_rate(before),
                    "finalize_rate_after": finalize_rate(after),
                },
            }
            code, raw = post_governance_event(company_id=cid, body=gov_body)
            if code >= 400:
                print(f"governance POST failed HTTP {code}: {raw}", file=sys.stderr)
                return 1
            print(raw, file=sys.stderr)
    except urllib.error.URLError as exc:
        print(f"company_os_promote_delta: network error: {exc}", file=sys.stderr)
        return 1
    except ValueError as exc:
        print(f"company_os_promote_delta: {exc}", file=sys.stderr)
        return 2
    except Exception as exc:
        print(f"company_os_promote_delta: {exc}", file=sys.stderr)
        return 1

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
