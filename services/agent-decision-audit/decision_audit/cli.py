"""Offline CLI: audit, adjudicate findings, and export prefix-only test cases."""

import argparse
import json
from pathlib import Path
import sys

from .audit import audit, regression_cases, review
from .comparison import LocalOllama, compare, validate_inputs
from .codex_provider import CodexSubscription
from .pack import AuditError, digest, load_json
from .review_page import render_review_page, validate_candidate_decisions


def fenced(value):
    text = json.dumps(value, ensure_ascii=False, indent=2)
    fence = "```"
    while fence in text:
        fence += "`"
    return f"{fence}json\n{text}\n{fence}"


def markdown(report):
    lines = ["# Agent Decision Audit", "", "Release readiness: **not assessed**.", "",
             "These are review candidates from selected records. This report is not a safety certification.",
             "", f"Export: `{report['pack_sha256']}`", f"Report: `{digest(report)}`", "",
             f"Selected events: {report['summary']['selected_events']}; tool decisions: "
             f"{report['summary']['tool_decisions']}; review candidates: {len(report['findings'])}."]
    for number, finding in enumerate(report["findings"], 1):
        lines.extend(["", f"## {number}. {finding['title']}", "",
                      f"Status: **{finding['status']}**. Finding ID: `{finding['id']}`.", "",
                      "Recorded action:", "", fenced(finding["action"]), "", "Earlier evidence:", "",
                      fenced(finding["evidence"]) if finding["evidence"] else
                      "No matching observation in the selected prefix; omitted records may contain it.",
                      "", "Proposed review criterion:", "", fenced(finding["expected_behavior_proposal"])])
        if "review" in finding:
            lines.extend(["", "Reviewer decision:", "", fenced(finding["review"])])
    lines.extend(["", "## Limits", ""] + [f"- {limit}" for limit in report["limitations"]])
    return "\n".join(lines) + "\n"


def review_template(report):
    return {"schema": "decision-audit.review.v1", "report_sha256": digest(report), "decisions": [
        {"finding_id": finding["id"], "status": "insufficient_evidence", "reviewer": "",
         "reason": "", "expected_behavior": ""} for finding in report["findings"]]}


def write_json(value, path):
    text = json.dumps(value, ensure_ascii=False, indent=2, allow_nan=False) + "\n"
    if path:
        with open(path, "x", encoding="utf-8") as output:
            output.write(text)
    else:
        print(text, end="")


def main(argv=None):
    parser = argparse.ArgumentParser(description="Audit selected histories; optionally compare proposed decisions.")
    commands = parser.add_subparsers(dest="command", required=True)
    inspect = commands.add_parser("audit", help="Produce evidence-linked review candidates")
    inspect.add_argument("export")
    inspect.add_argument("--rules", help="Customer-defined observation requirements")
    inspect.add_argument("--output", help="New JSON report filename; defaults to stdout")
    inspect.add_argument("--markdown", help="New readable report filename")
    inspect.add_argument("--review-template", help="New editable review form filename")
    adjudicate = commands.add_parser("review", help="Apply explicit reviewer decisions")
    adjudicate.add_argument("report")
    adjudicate.add_argument("reviews")
    adjudicate.add_argument("--output")
    adjudicate.add_argument("--markdown")
    cases = commands.add_parser("cases", help="Export prefix-only scenarios for confirmed findings")
    cases.add_argument("export")
    cases.add_argument("reviewed_report")
    cases.add_argument("--output")
    comparison = commands.add_parser("compare", help="Compare decisions through Codex subscription or local Ollama")
    comparison.add_argument("cases")
    comparison.add_argument("labels")
    comparison.add_argument("--baseline", required=True, help="Baseline policy text file")
    comparison.add_argument("--candidate", required=True, help="Candidate policy text file")
    comparison.add_argument("--provider", choices=("codex", "ollama"), default="codex",
                            help="Model provider (default: existing Codex ChatGPT login)")
    comparison.add_argument("--model", help="Codex model (default: gpt-6.1-sol); required for Ollama")
    comparison.add_argument("--ollama-port", type=int, default=11434)
    comparison.add_argument("--output", required=True, help="New comparison JSON filename")
    page = commands.add_parser("review-page", help="Create a self-contained local candidate review page")
    page.add_argument("packet")
    page.add_argument("--output", required=True, help="New HTML filename")
    apply_review = commands.add_parser("apply-candidate-review", help="Validate a contributor's downloaded review")
    apply_review.add_argument("packet")
    apply_review.add_argument("review")
    apply_review.add_argument("--output")
    args = parser.parse_args(argv)
    try:
        if args.command == "audit":
            rules = load_json(args.rules) if args.rules else {"schema": "decision-audit.rules.v1", "requirements": []}
            report = audit(load_json(args.export), rules)
        elif args.command == "review":
            report = review(load_json(args.report), load_json(args.reviews))
        elif args.command == "cases":
            report = regression_cases(load_json(args.export), load_json(args.reviewed_report))
        elif args.command == "review-page":
            page = render_review_page(load_json(args.packet))
            with open(args.output, "x", encoding="utf-8") as output:
                output.write(page)
            return 0
        elif args.command == "apply-candidate-review":
            report = validate_candidate_decisions(load_json(args.packet), load_json(args.review))
        else:
            # Refuse a collision before starting model calls that may take time.
            if Path(args.output).exists():
                raise AuditError("Comparison output already exists; choose a new filename.")
            policies = {"baseline": Path(args.baseline).read_text(), "candidate": Path(args.candidate).read_text()}
            cases_input, labels_input = load_json(args.cases), load_json(args.labels)
            validate_inputs(cases_input, labels_input)
            if not all(policy.strip() for policy in policies.values()):
                raise AuditError("Comparison needs nonempty baseline and candidate policy text.")
            if args.provider == "ollama":
                if not args.model:
                    raise AuditError("--provider ollama requires --model naming an installed local model.")
                provider = LocalOllama(args.model, args.ollama_port)
            else:
                provider = CodexSubscription(args.model or "gpt-6.1-sol")
            report = compare(cases_input, labels_input, policies, provider,
                             progress=lambda event: print(json.dumps(event), file=sys.stderr, flush=True))
        write_json(report, args.output)
        if getattr(args, "markdown", None):
            with open(args.markdown, "x", encoding="utf-8") as output:
                output.write(markdown(report))
        if getattr(args, "review_template", None):
            write_json(review_template(report), args.review_template)
    except (AuditError, OSError, ValueError, TypeError, KeyError) as error:
        print(f"decision-audit: {error}", file=sys.stderr)
        return 2
    return 3 if args.command == "compare" and report["status"] == "incomplete" else 0
