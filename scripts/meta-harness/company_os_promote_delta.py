#!/usr/bin/env python3
"""Prepare a digest-bound harness promotion proposal for governed Company OS review."""

from __future__ import annotations

import argparse
import hashlib
import importlib.util
import json
import math
import sys
from datetime import datetime, timezone
from pathlib import Path
from typing import Any


def _load_review_gate():
    path = Path(__file__).with_name("harness_review_gate.py")
    spec = importlib.util.spec_from_file_location("hsm_harness_review_gate", path)
    if spec is None or spec.loader is None:
        raise RuntimeError("could not load harness_review_gate.py")
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def _load_paired_gate():
    path = Path(__file__).with_name("paired_runtime_release_gate.py")
    spec = importlib.util.spec_from_file_location("hsm_paired_runtime_release_gate", path)
    if spec is None or spec.loader is None:
        raise RuntimeError("could not load paired_runtime_release_gate.py")
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def _load_delegated_gate():
    path = Path(__file__).with_name("delegated_improvement_gate.py")
    spec = importlib.util.spec_from_file_location("hsm_delegated_improvement_gate", path)
    if spec is None or spec.loader is None:
        raise RuntimeError("could not load delegated_improvement_gate.py")
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def _load_candidate_policy():
    path = Path(__file__).with_name("company_os_harness_candidate_policy.py")
    spec = importlib.util.spec_from_file_location("hsm_company_os_harness_candidate_policy", path)
    if spec is None or spec.loader is None:
        raise RuntimeError("could not load company_os_harness_candidate_policy.py")
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def _validate_full_cycle_evidence(candidate_id: str, candidate_bundle_path: Path, baseline_bundle_path: Path, review_path: Path) -> tuple[dict[str, Any], dict[str, Any]]:
    paired_gate = _load_paired_gate()
    candidate_bundle, _ = paired_gate.load_json(candidate_bundle_path)
    baseline_bundle, _ = paired_gate.load_json(baseline_bundle_path)
    schema_path = Path(__file__).resolve().parents[2] / "schemas" / "paired_runtime_release_bundle.v1.json"
    bundle_schema, _ = paired_gate.load_json(schema_path)
    voice_matrix_schema_path = Path(__file__).resolve().parents[2] / "schemas" / "company_os_voice_eval_matrix.v1.json"
    voice_matrix_schema, _ = paired_gate.load_json(voice_matrix_schema_path)
    paired = paired_gate.evaluate(
        candidate_bundle_path,
        baseline_bundle_path,
        candidate_bundle,
        baseline_bundle,
        bundle_schema,
        voice_matrix_schema,
    )
    if paired.get("verdict") != "pass":
        raise ValueError("paired runtime release gate failed:\n" + "\n".join(map(str, paired.get("findings", []))))
    if candidate_id and paired.get("candidate_id") != candidate_id:
        raise ValueError("paired runtime bundle candidate_id does not match this promotion")
    review = read_json(review_path)
    schema_path = Path(__file__).resolve().parents[2] / "schemas" / "company_os_harness_review.v1.json"
    schema = read_json(schema_path)
    repo_root = Path(__file__).resolve().parents[2]
    errors = _load_review_gate().validate(review, schema, candidate_id or None, repo_root=repo_root)
    if errors:
        raise ValueError("independent PR review gate failed:\n" + "\n".join(errors))
    if review.get("candidate_id") != paired.get("candidate_id"):
        raise ValueError("review and paired runtime reports refer to different candidates")
    if review.get("reviewed_head_commit") != paired.get("candidate_git_commit"):
        raise ValueError("PR review head commit does not match the paired runtime candidate commit")
    if review.get("resolution_head_commit") != paired.get("candidate_git_commit"):
        raise ValueError("review finding resolutions were not verified on the paired runtime candidate commit")
    if review.get("candidate_runtime_policy_digest") != paired.get("candidate_runtime_policy_digest"):
        raise ValueError("reviewers did not inspect the runtime policy evaluated by the candidate")
    return paired, review


def _file_sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def read_json(path: Path) -> Any:
    with path.open(encoding="utf-8") as f:
        return json.load(f)


def finalize_rate(obj: dict[str, Any]) -> float | None:
    v = obj.get("finalize_rate")
    if isinstance(v, (int, float)) and not isinstance(v, bool) and math.isfinite(v):
        return float(v)
    return None


def validate_metrics_pair(
    before: dict[str, Any], after: dict[str, Any], *, allow_regression: bool
) -> None:
    b = finalize_rate(before)
    a = finalize_rate(after)
    for label, metrics, rate in (("before", before, b), ("after", after, a)):
        if rate is None or not 0 <= rate <= 1:
            raise ValueError(f"{label} metrics require finite finalize_rate in [0, 1]")
        count = metrics.get("n")
        if not isinstance(count, int) or isinstance(count, bool) or count <= 0:
            raise ValueError(f"{label} metrics require positive integer n")
    if b is not None and a is not None and a < b and not allow_regression:
        raise ValueError(
            f"after finalize_rate lower than before ({a} < {b})"
        )

def _first_nonempty(*values):
    for v in values:
        if v is None:
            continue
        s = str(v).strip()
        if s:
            return s
    return ""


def validate_proposal_record(record, filled):
    """Require an attributable local proposal without asserting server approval."""
    promo_id = _first_nonempty(record.get("@id"), record.get("promotion_id"))
    if not promo_id:
        raise ValueError("proposal record requires @id")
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
            "proposal record requires source_trace_id or source_run_id "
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


def validate_promotion_proposal(record: dict[str, Any], candidate_dir: Path) -> list[str]:
    """Recheck a local proposal before it is submitted to governed policy review."""
    errors: list[str] = []
    if not isinstance(record, dict) or record.get("schema") != "hsm.company_os_harness_promotion_proposal.v1":
        return ["unsupported promotion proposal schema"]
    if record.get("kind") != "company_os_harness_promotion_proposal" or record.get("status") != "awaiting_governed_review":
        errors.append("proposal must await governed review")
    if record.get("scope") != "company_runtime_policy_candidate" or record.get("approved_by") or record.get("promoted_at"):
        errors.append("proposal must be company scoped and must not claim approval or activation")
    if record.get("allow_regression") is not False:
        errors.append("proposal cannot waive regression checks")
    if record.get("generalization_status") != "company_scoped_not_evaluated_for_global_harness":
        errors.append("proposal cannot claim global harness generalization")
    root = candidate_dir.resolve()
    if record.get("candidate_dir") != str(root):
        errors.append("proposal candidate directory differs from its location")

    def checked_json(path_key: str, digest_key: str, *, candidate_local: bool = False) -> Any | None:
        raw_path = record.get(path_key)
        if not isinstance(raw_path, str) or not raw_path:
            errors.append(f"{path_key} is missing")
            return None
        path = Path(raw_path)
        if path.is_symlink() or not path.is_file():
            errors.append(f"{path_key} must be a regular non-symlink file")
            return None
        if candidate_local and path.resolve().parent != root:
            errors.append(f"{path_key} must be directly inside the candidate directory")
            return None
        raw = path.read_bytes()
        if hashlib.sha256(raw).hexdigest() != record.get(digest_key):
            errors.append(f"{digest_key} does not match file bytes")
            return None
        try:
            return json.loads(raw)
        except (UnicodeDecodeError, json.JSONDecodeError):
            errors.append(f"{path_key} is not valid JSON")
            return None

    filled = checked_json("filled_delta", "filled_delta_sha256", candidate_local=True)
    policy = checked_json("policy_path", "policy_sha256", candidate_local=True)
    baseline_policy = checked_json("baseline_policy_path", "baseline_policy_sha256", candidate_local=True)
    before = checked_json("before_metrics_path", "before_metrics_sha256")
    after = checked_json("after_metrics_path", "after_metrics_sha256")
    if isinstance(before, dict) and isinstance(after, dict):
        try:
            validate_metrics_pair(before, after, allow_regression=False)
        except ValueError as error:
            errors.append(str(error))
        if before != record.get("before_metrics") or after != record.get("after_metrics"):
            errors.append("metric contents differ from proposal snapshot")
    else:
        errors.append("metrics files must contain objects")
    if isinstance(filled, dict) and isinstance(policy, dict) and isinstance(baseline_policy, dict):
        filled_dir = filled.get("candidate_dir")
        if not isinstance(filled_dir, str) or Path(filled_dir).resolve() != root:
            errors.append("filled delta candidate_dir differs from proposal directory")
        policy_module = _load_candidate_policy()
        errors.extend(policy_module.validate_runtime_policy_candidate(policy, filled))
        try:
            if policy != policy_module.build_runtime_policy_candidate(baseline_policy, filled):
                errors.append("candidate policy differs from selected baseline-plus-delta build")
            if policy_module.runtime_policy_digest(policy) != record.get("candidate_runtime_policy_digest"):
                errors.append("candidate runtime policy digest differs from proposal")
            if policy_module.runtime_policy_digest(baseline_policy) != record.get("baseline_runtime_policy_digest"):
                errors.append("baseline runtime policy digest differs from proposal")
        except (TypeError, ValueError) as error:
            errors.append(str(error))
        paired_snapshot = record.get("paired_runtime_release_gate_report")
        if not isinstance(paired_snapshot, dict) or record.get("candidate_id") != paired_snapshot.get("candidate_id"):
            errors.append("candidate identity differs from paired release report")
    else:
        errors.append("filled delta and both runtime policies must contain objects")
    for path_key, digest_key in (
        ("paired_runtime_candidate_bundle", "paired_runtime_candidate_bundle_sha256"),
        ("paired_runtime_baseline_bundle", "paired_runtime_baseline_bundle_sha256"),
        ("review_report", "review_report_sha256"),
        ("delegated_workflow_report", "delegated_workflow_report_sha256"),
    ):
        checked_json(path_key, digest_key)
    if not errors:
        try:
            paired, review = _validate_full_cycle_evidence(
                str(record["candidate_id"]), Path(record["paired_runtime_candidate_bundle"]),
                Path(record["paired_runtime_baseline_bundle"]), Path(record["review_report"]),
            )
            if paired != record.get("paired_runtime_release_gate_report"):
                errors.append("paired runtime report differs from proposal snapshot")
            if paired.get("candidate_runtime_policy_digest") != record.get("candidate_runtime_policy_digest"):
                errors.append("candidate policy was not executed by paired evaluation")
            if paired.get("baseline_runtime_policy_digest") != record.get("baseline_runtime_policy_digest"):
                errors.append("baseline policy was not executed by paired evaluation")
            if review.get("candidate_id") != record.get("candidate_id"):
                errors.append("review candidate identity differs from proposal")
            delegated_path = Path(record["delegated_workflow_report"])
            if delegated_path.resolve().parent != root or delegated_path.is_symlink():
                errors.append("delegated workflow report must be directly inside the candidate directory")
            else:
                delegated = read_json(delegated_path)
                errors.extend(_load_delegated_gate().validate_report(
                    delegated, candidate_id=str(record["candidate_id"]),
                    trace_path=root / "results" / "delegated_improvement_workflow.ndjson",
                    input_packet_path=root / "delegated_improvement_input.json", candidate_dir=root,
                ))
        except (KeyError, OSError, ValueError) as error:
            errors.append(str(error))
    return errors



def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--candidate-id", default="", help="Logical candidate label for the proposal")
    parser.add_argument("--filled-delta", type=Path, help="Path to *.filled.json")
    parser.add_argument("--policy-path", type=Path, help="exact candidate RuntimePolicy JSON")
    parser.add_argument("--baseline-policy", type=Path, help="exact baseline RuntimePolicy JSON used to build candidate")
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
        help="Deprecated: approval must be verified by Company OS governance",
    )
    parser.add_argument(
        "--allow-regression",
        action="store_true",
        help="Deprecated: regression cannot be waived for a proposal",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Validate available inputs and print a preview without writing",
    )
    parser.add_argument(
        "--post-governance",
        action="store_true",
        help="Unsupported: governed promotion must use the authenticated runtime policy route",
    )
    parser.add_argument("--source-trace-id", default="", help="Provenance trace id")
    parser.add_argument("--source-run-id", default="", help="Provenance agent run id")
    parser.add_argument("--paired-runtime-candidate", type=Path, help="Candidate paired speech-to-speech/cascaded bundle")
    parser.add_argument("--paired-runtime-baseline", type=Path, help="Baseline paired speech-to-speech/cascaded bundle")
    parser.add_argument("--review-report", type=Path, help="Passing independent PR review report")
    parser.add_argument(
        "--delegated-workflow-report",
        type=Path,
        help="Complete governed harness/simulator/grader report (default: <candidate-dir>/delegated_improvement_workflow.json)",
    )
    args = parser.parse_args()

    missing: list[str] = []
    for label, p in (
        ("--filled-delta", args.filled_delta),
        ("--policy-path", args.policy_path),
        ("--baseline-policy", args.baseline_policy),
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
        filled_dir = filled.get("candidate_dir")
        if not isinstance(filled_dir, str) or Path(filled_dir).resolve() != cand_dir:
            raise ValueError("filled delta candidate_dir does not match selected candidate directory")
        if args.filled_delta.is_symlink() or args.policy_path.is_symlink() or args.baseline_policy.is_symlink():
            raise ValueError("filled delta and runtime policies must not be symlinks")
        if args.filled_delta.resolve().parent != cand_dir:
            raise ValueError("filled delta must be directly inside the candidate directory")
        if args.policy_path.resolve().parent != cand_dir:
            raise ValueError("candidate runtime policy must be directly inside the candidate directory")
        if args.baseline_policy.resolve().parent != cand_dir:
            raise ValueError("baseline runtime policy must be directly inside the candidate directory")
        if args.approved_by.strip():
            raise ValueError("--approved-by is not authenticated approval; submit this proposal to Company OS governance")
        if args.post_governance:
            raise ValueError("--post-governance cannot promote a local artifact; use the governed runtime policy route")
        if args.allow_regression:
            raise ValueError("--allow-regression cannot waive promotion quality gates")
        policy = read_json(args.policy_path)
        baseline_policy = read_json(args.baseline_policy)
        if not isinstance(policy, dict):
            raise ValueError("candidate runtime policy must be a JSON object")
        if not isinstance(baseline_policy, dict):
            raise ValueError("baseline runtime policy must be a JSON object")
        candidate_policy = _load_candidate_policy()
        policy_errors = candidate_policy.validate_runtime_policy_candidate(policy, filled)
        if policy_errors:
            raise ValueError("candidate runtime policy does not match filled delta:\n" + "\n".join(policy_errors))
        if policy != candidate_policy.build_runtime_policy_candidate(baseline_policy, filled):
            raise ValueError("candidate policy contains changes beyond the selected filled delta")
        policy_digest = candidate_policy.runtime_policy_digest(policy)
        baseline_policy_digest = candidate_policy.runtime_policy_digest(baseline_policy)

        paired_report = None
        review_report = None
        delegated_report = None
        delegated_path = None
        delegated_digest = None
        paired_paths = (args.paired_runtime_candidate, args.paired_runtime_baseline)
        if any(path is not None for path in paired_paths) or args.review_report is not None:
            if any(path is None for path in paired_paths) or args.review_report is None:
                raise ValueError("--paired-runtime-candidate, --paired-runtime-baseline, and --review-report are required together")
            if not all(path.is_file() for path in (*paired_paths, args.review_report)):
                raise ValueError("paired runtime bundle and review report paths must all exist")
            paired_report, review_report = _validate_full_cycle_evidence(
                args.candidate_id.strip(), args.paired_runtime_candidate, args.paired_runtime_baseline, args.review_report
            )
            if paired_report.get("candidate_runtime_policy_digest") != policy_digest:
                raise ValueError("candidate policy bytes do not match the policy observed during paired runtime evaluation")
            if paired_report.get("baseline_runtime_policy_digest") != baseline_policy_digest:
                raise ValueError("baseline policy bytes do not match the policy observed during paired runtime evaluation")
            delegated_input_path = args.delegated_workflow_report or (cand_dir / "delegated_improvement_workflow.json")
            if delegated_input_path.is_symlink():
                raise ValueError("delegated workflow report must not be a symlink")
            delegated_path = delegated_input_path.resolve()
            try:
                delegated_path.relative_to(cand_dir)
            except ValueError as exc:
                raise ValueError("delegated workflow report must be inside the candidate directory") from exc
            if not delegated_path.is_file() or delegated_path.is_symlink():
                raise ValueError("complete delegated workflow report is required inside the candidate directory")
            trace_path = cand_dir / "results" / "delegated_improvement_workflow.ndjson"
            input_packet_path = cand_dir / "delegated_improvement_input.json"
            delegated_report = read_json(delegated_path)
            delegated_errors = _load_delegated_gate().validate_report(
                delegated_report,
                candidate_id=str(paired_report.get("candidate_id", "")),
                trace_path=trace_path,
                input_packet_path=input_packet_path,
                candidate_dir=cand_dir,
            )
            if delegated_errors:
                raise ValueError("governed delegated improvement gate failed:\n" + "\n".join(delegated_errors))
            delegated_digest = _file_sha256(delegated_path)

        prepared_at = datetime.now(timezone.utc).replace(microsecond=0).isoformat()
        safe_ts = prepared_at.replace(":", "").replace("+00:00", "Z")
        candidate_label = args.candidate_id.strip() or (paired_report or {}).get("candidate_id") or cand_dir.name
        if args.source_trace_id.strip():
            filled = {**filled, "source_trace_id": args.source_trace_id.strip()}
        if args.source_run_id.strip():
            filled = {**filled, "source_run_id": args.source_run_id.strip()}

        record: dict[str, Any] = {
            "@context": "https://permute.ai/hsm-ii/context/v1",
            "@type": "HarnessPromotionProposal",
            "@id": f"urn:hsm:harness-promotion-proposal:{candidate_label}:{safe_ts}",
            "kind": "company_os_harness_promotion_proposal",
            "schema": "hsm.company_os_harness_promotion_proposal.v1",
            "schema_version": "1",
            "artifact_kind": "runtime_policy_candidate",
            "scope": "company_runtime_policy_candidate",
            "status": "awaiting_governed_review",
            "prepared_at": prepared_at,
            "candidate_id": candidate_label,
            "candidate_dir": str(cand_dir),
            "filled_delta": str(args.filled_delta.resolve()),
            "filled_delta_sha256": _file_sha256(args.filled_delta),
            "policy_path": str(args.policy_path.resolve()),
            "policy_sha256": _file_sha256(args.policy_path),
            "candidate_runtime_policy_digest": policy_digest,
            "baseline_policy_path": str(args.baseline_policy.resolve()),
            "baseline_policy_sha256": _file_sha256(args.baseline_policy),
            "baseline_runtime_policy_digest": baseline_policy_digest,
            "before_metrics_path": str(args.before_metrics.resolve()),
            "before_metrics": before,
            "before_metrics_sha256": _file_sha256(args.before_metrics),
            "after_metrics_path": str(args.after_metrics.resolve()),
            "after_metrics": after,
            "after_metrics_sha256": _file_sha256(args.after_metrics),
            "allow_regression": args.allow_regression,
            "generalization_status": "company_scoped_not_evaluated_for_global_harness",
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
        if paired_report is not None and review_report is not None:
            record.update({
                "paired_runtime_candidate_bundle": str(args.paired_runtime_candidate.resolve()),
                "paired_runtime_candidate_bundle_sha256": _file_sha256(args.paired_runtime_candidate),
                "paired_runtime_baseline_bundle": str(args.paired_runtime_baseline.resolve()),
                "paired_runtime_baseline_bundle_sha256": _file_sha256(args.paired_runtime_baseline),
                "paired_runtime_release_gate_report": paired_report,
                "review_report": str(args.review_report.resolve()),
                "review_report_sha256": _file_sha256(args.review_report),
                "delegated_workflow_report": str(delegated_path),
                "delegated_workflow_report_sha256": delegated_digest,
                "delegated_input_packet": str(input_packet_path.resolve()),
                "delegated_input_packet_sha256": delegated_report.get("input_sha256"),
                "delegated_orchestrator_trace": str(trace_path.resolve()),
                "delegated_orchestrator_trace_sha256": delegated_report.get("orchestrator", {}).get("trace_sha256"),
            })

        if args.dry_run:
            record["kind"] = "company_os_harness_promotion_proposal_dry_run"
            record["status"] = "artifact_preview"
            try:
                validate_proposal_record(record, filled)
            except ValueError as exc:
                print(f"company_os_promote_delta: dry-run gate would fail: {exc}", file=sys.stderr)
                return 2
            print(json.dumps(record, indent=2, ensure_ascii=False))
            return 0

        if paired_report is None or review_report is None:
            raise ValueError(
                "promotion requires passing paired runtime bundles and independent PR review evidence; "
                "use --dry-run for artifact-only validation"
            )

        validate_proposal_record(record, filled)
        proposal_errors = validate_promotion_proposal(record, cand_dir)
        if proposal_errors:
            raise ValueError("promotion proposal validation failed:\n" + "\n".join(proposal_errors))
        proposals_dir = cand_dir / "proposals"
        proposals_dir.mkdir(parents=True, exist_ok=True)
        out_path = proposals_dir / f"proposal_{safe_ts}.json"
        with out_path.open("x", encoding="utf-8") as stream:
            json.dump(record, stream, indent=2, ensure_ascii=False)
            stream.write("\n")
        print(out_path)
    except ValueError as exc:
        print(f"company_os_promote_delta: {exc}", file=sys.stderr)
        return 2
    except Exception as exc:
        print(f"company_os_promote_delta: {exc}", file=sys.stderr)
        return 1

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
