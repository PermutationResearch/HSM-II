#!/usr/bin/env python3
"""Validate independent PR review evidence for harness candidate promotion."""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import subprocess
import sys
from pathlib import Path
from typing import Any

from jsonschema import Draft202012Validator, FormatChecker

from company_os_harness_candidate_policy import runtime_policy_digest


def _ancestor(repo_root: Path, ancestor: str, descendant: str) -> bool:
    result = subprocess.run(
        ["git", "merge-base", "--is-ancestor", ancestor, descendant],
        cwd=repo_root,
        capture_output=True,
        check=False,
    )
    return result.returncode == 0


def _canonical_report_digest(report: dict[str, Any]) -> str:
    raw = json.dumps(report, ensure_ascii=False, indent=2, sort_keys=True) + "\n"
    return hashlib.sha256(raw.encode("utf-8")).hexdigest()


def _reviewed_diff(repo_root: Path, base: str, head: str) -> bytes | None:
    result = subprocess.run(
        ["git", "diff", "--binary", "--no-ext-diff", f"{base}...{head}"],
        cwd=repo_root, capture_output=True, check=False,
    )
    if result.returncode != 0 or not result.stdout:
        return None
    return result.stdout


def validate(
    report: Any,
    schema: dict[str, Any],
    candidate_id: str | None = None,
    *,
    repo_root: Path | None = None,
) -> list[str]:
    if not isinstance(report, dict):
        return ["review report must be a JSON object"]
    validator = Draft202012Validator(schema, format_checker=FormatChecker())
    errors = [
        f"schema violation at {list(error.absolute_path)}: {error.message}"
        for error in validator.iter_errors(report)
    ]
    if candidate_id and report.get("candidate_id") != candidate_id:
        errors.append("review report candidate_id does not match the promotion candidate")
    if repo_root is None:
        errors.append("review report requires a repository to verify its Git diff")
    draft = report.get("review_draft")
    if not isinstance(draft, dict) or draft.get("schema_version") != "hsm.company_os.harness_review_draft.v1":
        errors.append("review report requires its completed reviewer draft")
    else:
        if _canonical_report_digest(draft) != report.get("review_draft_sha256"):
            errors.append("review draft digest does not match")
        review_input = draft.get("review_input")
        if not isinstance(review_input, dict) or review_input.get("protocol") != "hsm.company_os.harness_review_input.v1":
            errors.append("review draft lacks the original reviewer input")
            input_digest = None
        else:
            for field in ("candidate_id", "pull_request", "base_commit", "reviewed_head_commit", "diff_sha256", "prior_reviews"):
                if review_input.get(field) != draft.get(field):
                    errors.append(f"reviewer input {field} differs from draft")
            policy = review_input.get("candidate_runtime_policy")
            if not isinstance(policy, dict):
                errors.append("reviewer input lacks the candidate runtime policy")
            else:
                try:
                    observed_policy_digest = runtime_policy_digest(policy)
                except (TypeError, ValueError):
                    observed_policy_digest = None
                if observed_policy_digest != report.get("candidate_runtime_policy_digest"):
                    errors.append("reviewed candidate policy digest does not match")
            if review_input.get("candidate_runtime_policy_digest") != report.get("candidate_runtime_policy_digest"):
                errors.append("reviewer input policy digest differs from final report")
            input_digest = hashlib.sha256(json.dumps(review_input, ensure_ascii=False, sort_keys=True).encode("utf-8")).hexdigest()
        for field in ("candidate_id", "pull_request", "base_commit", "reviewed_head_commit", "diff_sha256", "candidate_runtime_policy_digest", "prior_reviews"):
            if draft.get(field) != report.get(field):
                errors.append(f"review {field} differs from its reviewer draft")
        draft_reviewers = draft.get("reviewers")
        if not isinstance(draft_reviewers, list) or len(draft_reviewers) < 2:
            errors.append("review draft requires two completed reviewer executions")
        else:
            seen_commands: set[tuple[str, ...]] = set()
            input_digests: set[str] = set()
            for draft_reviewer in draft_reviewers:
                if not isinstance(draft_reviewer, dict) or draft_reviewer.get("error"):
                    errors.append("review draft contains a failed reviewer execution")
                    continue
                execution = draft_reviewer.get("execution")
                if not isinstance(execution, dict):
                    errors.append("review draft lacks reviewer execution receipt")
                    continue
                command = execution.get("command")
                if not isinstance(command, list) or not command or not all(isinstance(arg, str) and arg for arg in command):
                    errors.append("reviewer execution command must be a non-empty argv array")
                else:
                    command_key = tuple(command)
                    if command_key in seen_commands:
                        errors.append("reviewer execution commands must be distinct")
                    seen_commands.add(command_key)
                if execution.get("exit_code") != 0:
                    errors.append("reviewer execution must have exited successfully")
                output = execution.get("output")
                if not isinstance(output, str) or len(output.encode("utf-8")) > 2 * 1024 * 1024:
                    errors.append("reviewer execution requires bounded raw output")
                else:
                    if hashlib.sha256(output.encode("utf-8")).hexdigest() != execution.get("output_sha256"):
                        errors.append("reviewer execution output digest does not match")
                    try:
                        parsed_output = json.loads(output)
                    except json.JSONDecodeError:
                        parsed_output = None
                    if not isinstance(parsed_output, dict) or not isinstance(parsed_output.get("findings"), list):
                        errors.append("reviewer execution output must contain findings")
                    else:
                        observed = parsed_output["findings"]
                        saved = draft_reviewer.get("findings")
                        if not isinstance(saved, list) or len(saved) != len(observed):
                            errors.append("reviewer draft findings differ from execution output")
                        else:
                            for original, normalized in zip(observed, saved):
                                if not isinstance(original, dict) or not isinstance(normalized, dict) or any(
                                    normalized.get(field) != original.get(field) for field in ("id", "severity", "summary", "evidence")
                                ):
                                    errors.append("reviewer draft findings differ from execution output")
                                    break
                for field in ("input_sha256", "output_sha256"):
                    if not re.fullmatch(r"[a-f0-9]{64}", str(execution.get(field, ""))):
                        errors.append(f"reviewer execution {field} must be SHA-256")
                if input_digest and execution.get("input_sha256") != input_digest:
                    errors.append("reviewer execution input digest does not match saved input")
                input_digests.add(str(execution.get("input_sha256", "")))
            if len(input_digests) != 1:
                errors.append("reviewers must receive identical review input")
    reviewers = report.get("reviewers")
    if not isinstance(reviewers, list):
        return errors
    reviewer_ids = [str(row.get("reviewer_id", "")).strip() for row in reviewers if isinstance(row, dict)]
    if len(set(reviewer_ids)) != len(reviewers):
        errors.append("reviewer_id values must be unique; reviews must be independent")
    if isinstance(draft, dict) and isinstance(draft.get("reviewers"), list):
        draft_reviewers_by_id = {
            row.get("reviewer_id"): row for row in draft["reviewers"] if isinstance(row, dict)
        }
        if len(draft_reviewers_by_id) != len(draft["reviewers"]) or set(reviewer_ids) != set(draft_reviewers_by_id):
            errors.append("final reviewer identities differ from executed reviewer draft")
        for reviewer in reviewers:
            if not isinstance(reviewer, dict):
                continue
            source = draft_reviewers_by_id.get(reviewer.get("reviewer_id"))
            if not isinstance(source, dict):
                continue
            draft_ids = [row.get("id") for row in source.get("findings", []) if isinstance(row, dict)]
            final_ids = [row.get("id") for row in reviewer.get("findings", []) if isinstance(row, dict)]
            if len(draft_ids) != len(source.get("findings", [])) or sorted(map(str, draft_ids)) != sorted(map(str, final_ids)):
                errors.append(f"reviewer {reviewer.get('reviewer_id')!r} findings differ from executed draft")
    for reviewer in reviewers:
        if not isinstance(reviewer, dict):
            continue
        findings = reviewer.get("findings")
        if not isinstance(findings, list):
            continue
        reviewer_finding_ids: set[str] = set()
        for finding in findings:
            if not isinstance(finding, dict):
                continue
            finding_id = str(finding.get("id", "")).strip()
            if finding_id in reviewer_finding_ids:
                errors.append(f"reviewer {reviewer.get('reviewer_id')!r} repeats finding id {finding_id!r}")
            reviewer_finding_ids.add(finding_id)
            if finding.get("disposition") == "rejected" and not str(finding.get("reason", "")).strip():
                errors.append(f"rejected finding {finding_id!r} requires an evidence-based reason")
            if finding.get("disposition") == "fixed":
                test = finding.get("test_evidence")
                if not isinstance(test, dict):
                    errors.append(f"fixed finding {finding_id!r} requires test evidence")
                    continue
                command = test.get("command")
                output = test.get("output")
                commit = test.get("commit")
                if not isinstance(test.get("test_name"), str) or not test["test_name"].strip():
                    errors.append(f"fixed finding {finding_id!r} requires a named test")
                if not isinstance(command, list) or not command or not all(isinstance(part, str) and part for part in command):
                    errors.append(f"fixed finding {finding_id!r} requires a JSON argv test command")
                if test.get("exit_code") != 0:
                    errors.append(f"fixed finding {finding_id!r} test must have exit_code 0")
                if not isinstance(output, str) or not output.strip() or len(output.encode("utf-8")) > 262144:
                    errors.append(f"fixed finding {finding_id!r} requires non-empty test output up to 256 KiB")
                elif hashlib.sha256(output.encode("utf-8")).hexdigest() != test.get("output_sha256"):
                    errors.append(f"fixed finding {finding_id!r} test output digest does not match")
                if not isinstance(commit, str) or not re.fullmatch(r"[a-f0-9]{40,64}", commit):
                    errors.append(f"fixed finding {finding_id!r} test evidence requires a lowercase commit id")
                elif commit not in str(finding.get("evidence", "")):
                    errors.append(f"fixed finding {finding_id!r} evidence must cite the tested commit")
    if not re.fullmatch(r"[a-f0-9]{64}", str(report.get("diff_sha256", ""))):
        errors.append("diff_sha256 must be lowercase SHA-256")
    if not re.fullmatch(r"[a-f0-9]{40,64}", str(report.get("reviewed_head_commit", ""))):
        errors.append("reviewed_head_commit must be a lowercase Git commit id")
    reviewed_head = str(report.get("reviewed_head_commit", ""))
    base_commit = str(report.get("base_commit", ""))
    if not re.fullmatch(r"[a-f0-9]{40,64}", base_commit):
        errors.append("base_commit must be a lowercase Git commit id")
    elif repo_root:
        raw_diff = _reviewed_diff(repo_root, base_commit, reviewed_head)
        if raw_diff is None:
            errors.append("reviewed Git diff is unavailable or empty")
        else:
            if hashlib.sha256(raw_diff).hexdigest() != report.get("diff_sha256"):
                errors.append("diff_sha256 does not match the reviewed Git diff")
            if isinstance(draft, dict) and isinstance(draft.get("review_input"), dict):
                if draft["review_input"].get("diff_utf8") != raw_diff.decode("utf-8", errors="replace"):
                    errors.append("saved reviewer input differs from the reviewed Git diff")
    resolution_head = str(report.get("resolution_head_commit", ""))
    if not re.fullmatch(r"[a-f0-9]{40,64}", resolution_head):
        errors.append("resolution_head_commit must be a lowercase Git commit id")
    elif repo_root and not _ancestor(repo_root, reviewed_head, resolution_head):
        errors.append("reviewed_head_commit must be an ancestor of resolution_head_commit")
    if repo_root and resolution_head and not _ancestor(repo_root, resolution_head, subprocess.run(
        ["git", "rev-parse", "HEAD"], cwd=repo_root, capture_output=True, text=True, check=True
    ).stdout.strip()):
        errors.append("resolution_head_commit is not present in the current repository HEAD")

    prior_reviews = report.get("prior_reviews")
    if isinstance(prior_reviews, list):
        for index, prior in enumerate(prior_reviews):
            if not isinstance(prior, dict) or not isinstance(prior.get("report"), dict):
                continue
            prior_report = prior["report"]
            if _canonical_report_digest(prior_report) != prior.get("report_sha256"):
                errors.append(f"prior_reviews[{index}] report digest does not match")
            errors.extend(
                f"prior_reviews[{index}]: {error}"
                for error in validate(prior_report, schema, candidate_id, repo_root=repo_root)
            )
            if prior_report.get("pull_request") != report.get("pull_request"):
                errors.append(f"prior_reviews[{index}] belongs to a different pull request")
            prior_resolution = str(prior_report.get("resolution_head_commit", ""))
            if repo_root and not _ancestor(repo_root, prior_resolution, reviewed_head):
                errors.append(f"prior_reviews[{index}] resolution head is not an ancestor of the reviewed head")

    if reviewers:
        for reviewer in reviewers:
            if not isinstance(reviewer, dict):
                continue
            for finding in reviewer.get("findings", []):
                if not isinstance(finding, dict) or finding.get("disposition") != "fixed":
                    continue
                test = finding.get("test_evidence")
                commit = test.get("commit") if isinstance(test, dict) else None
                if isinstance(commit, str) and repo_root and not _ancestor(repo_root, commit, resolution_head):
                    errors.append(f"fixed finding {finding.get('id')!r} test commit is not present at resolution_head_commit")
    return errors


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("report", type=Path)
    parser.add_argument("--candidate-id")
    parser.add_argument("--repo", type=Path, default=Path(__file__).resolve().parents[2], help="repository for Git diff and commit checks")
    args = parser.parse_args()
    try:
        report = json.loads(args.report.read_text(encoding="utf-8"))
        schema_path = Path(__file__).resolve().parents[2] / "schemas" / "company_os_harness_review.v1.json"
        schema = json.loads(schema_path.read_text(encoding="utf-8"))
        errors = validate(report, schema, args.candidate_id, repo_root=args.repo.resolve(strict=True))
    except (OSError, UnicodeDecodeError, json.JSONDecodeError) as error:
        print(f"harness review gate: {error}", file=sys.stderr)
        return 2
    if errors:
        print(json.dumps({"verdict": "fail", "findings": errors}, indent=2))
        return 1
    print(json.dumps({"verdict": "pass", "candidate_id": report["candidate_id"], "pull_request": report["pull_request"]}, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
