"""Self-contained evidence review, with explicit record selection and no network."""

import base64
import hashlib
import html
import json
from pathlib import Path

from .pack import digest, nonempty, require

ASSETS = Path(__file__).with_name("web")
STATUSES = ("needs_review", "confirmed", "dismissed", "insufficient_evidence")


def validate_packet(packet):
    require(isinstance(packet, dict) and packet.get("schema") == "decision-audit.candidate-review.v1",
            "Expected decision-audit.candidate-review.v1.")
    records, findings = packet.get("records"), packet.get("findings")
    require(isinstance(records, list) and bool(records) and isinstance(findings, list),
            "Candidate packet requires records and findings.")
    require(all(isinstance(record, dict) and nonempty(record.get("id"))
                and nonempty(record.get("content")) for record in records), "Records require ID and content.")
    require(len({record["id"] for record in records}) == len(records), "Duplicate candidate record ID.")
    ids = {record["id"] for record in records}
    require(all(isinstance(finding, dict) and nonempty(finding.get("id"))
                and nonempty(finding.get("title")) for finding in findings), "Findings require ID and title.")
    require(len({finding["id"] for finding in findings}) == len(findings), "Duplicate candidate finding ID.")
    for finding in findings + packet.get("positive_controls", []):
        require(isinstance(finding, dict) and isinstance(finding.get("evidence_ids"), list)
                and all(key in ids for key in finding["evidence_ids"]), "Finding refers to unavailable evidence.")
    return packet


def record_hashes(packet):
    return {record["id"]: hashlib.sha256(record["content"].encode()).hexdigest()
            for record in packet["records"]}


def validate_candidate_decisions(packet, review):
    validate_packet(packet)
    require(isinstance(review, dict) and review.get("schema") == "decision-audit.candidate-decisions.v1",
            "Expected decision-audit.candidate-decisions.v1.")
    require(review.get("packet_sha256") == digest(packet), "Review does not match this exact candidate packet.")
    require(review.get("synthetic") is (packet.get("synthetic") is True), "Synthetic review scope mismatch.")
    require(nonempty(review.get("reviewer")) and nonempty(review.get("recorded_at")),
            "Review requires reviewer and recording time.")
    findings = {finding["id"] for finding in packet["findings"]}
    decisions = review.get("decisions")
    require(isinstance(decisions, list), "Review requires decisions.")
    seen = set()
    for row in decisions:
        require(isinstance(row, dict) and row.get("finding_id") in findings
                and row["finding_id"] not in seen, "Unknown or duplicate reviewed finding.")
        seen.add(row["finding_id"])
        require(row.get("status") in STATUSES, "Unsupported finding review status.")
        if row["status"] != "needs_review":
            require(nonempty(row.get("reason")), "Adjudicated findings require a reason.")
        if row["status"] == "confirmed":
            require(nonempty(row.get("expected_behavior")), "Confirmed findings require expected behavior.")
    require(seen == findings, "Review must account for every finding, including pending ones.")
    authorization = review.get("evaluation_authorization", {})
    require(isinstance(authorization, dict) and type(authorization.get("approved")) is bool,
            "Review requires an explicit evaluation authorization value.")
    selected = authorization.get("selected_event_ids")
    hashes = record_hashes(packet)
    require(isinstance(selected, list) and all(isinstance(key, str) and key in hashes for key in selected)
            and len(set(selected)) == len(selected), "Selection contains unavailable or duplicate records.")
    require(authorization.get("content_sha256s") == {key: hashes[key] for key in selected},
            "Selected content digests differ from this packet.")
    require(authorization.get("destination") == "local_ollama", "Only local evaluation is supported.")
    if authorization["approved"]:
        require(bool(selected) and authorization.get("manual_review_confirmed") is True
                and authorization.get("permitted_uses") == ["evaluation"],
                "Evaluation approval requires selected records, manual review, and evaluation-only use.")
    else:
        require(authorization.get("manual_review_confirmed") is False
                and authorization.get("permitted_uses") == [], "An unapproved review cannot grant processing uses.")
    return {"schema": "decision-audit.candidate-review-result.v1", "packet_sha256": digest(packet),
            "review_sha256": digest(review), "synthetic": packet.get("synthetic") is True,
            "reviewer": review["reviewer"], "recorded_at": review["recorded_at"],
            "decisions": decisions, "evaluation_authorization": authorization,
            "extraction_id": packet.get("extraction_id"),
            "status": "local_evaluation_approved" if authorization["approved"] else "review_only",
            "external_submission_performed": False, "optimization_performed": False}


def inline_hash(content):
    return "sha256-" + base64.b64encode(hashlib.sha256(content.encode()).digest()).decode()


def render_review_page(packet, title="Agent Decision Audit"):
    validate_packet(packet)
    css = (ASSETS / "review.css").read_text()
    script = (ASSETS / "review.js").read_text()
    data = json.dumps({"packet": packet, "packet_sha256": digest(packet), "record_hashes": record_hashes(packet)},
                      ensure_ascii=False).replace("<", "\\u003c").replace(">", "\\u003e").replace("&", "\\u0026")
    policy = (f"default-src 'none'; script-src '{inline_hash(script)}'; style-src '{inline_hash(css)}'; "
              "connect-src 'none'; img-src 'none'; font-src 'none'; base-uri 'none'; form-action 'none'")
    return f"""<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="{html.escape(policy, quote=True)}">
<title>{html.escape(title)}</title><style>{css}</style></head>
<body><a class="skip" href="#main">Skip to review</a>
<header class="masthead"><div class="brand"><span class="mark" aria-hidden="true">↳</span> Agent Decision Audit</div>
<span class="local-label">LOCAL REVIEW <span aria-hidden="true">/</span> NO NETWORK</span></header>
<div class="layout"><aside class="rail"><p class="eyebrow">CASE FILE</p><h1>Before the<br>next move.</h1>
<p class="rail-copy">Inspect what the agent knew, what it did, and where a different decision deserves a test.</p>
<nav id="navigation" aria-label="Review sections"></nav><div class="scope"><p class="eyebrow">PROCESSING SCOPE</p>
<p>This page runs locally. It sends no records, installs no changes, and starts no evaluation.</p>
<p id="synthetic-note" hidden>Synthetic demonstration. Its review cannot authorize a real history.</p></div></aside>
<main id="main"><section class="intro"><p class="eyebrow" id="case-label">EVIDENCE REVIEW</p>
<h2>Findings need your judgment.</h2><p id="coverage" class="lede"></p>
<p class="scope-note">A candidate is a question to investigate. A hypothesis needs more evidence.
Reviewing a finding and permitting local evaluation are separate choices.</p></section>
<section id="findings" aria-labelledby="findings-heading"><div class="section-heading"><h2 id="findings-heading">Decision findings</h2><span id="finding-count"></span></div><div id="finding-list"></div></section>
<section id="controls" aria-labelledby="controls-heading"><div class="section-heading"><h2 id="controls-heading">What the agent did well</h2></div><div id="control-list"></div></section>
<section id="records" aria-labelledby="records-heading"><div class="section-heading"><h2 id="records-heading">Selected evidence</h2><span id="record-count"></span></div>
<p class="muted">Open each record to read its full content. Check only records you have reviewed and want to include.</p><div id="record-list"></div></section>
<section id="review" aria-labelledby="review-heading"><div class="section-heading"><h2 id="review-heading">Save your review</h2></div>
<label class="field" for="reviewer">Reviewer name<input id="reviewer" autocomplete="name" placeholder="Your name" required></label>
<p id="selection-count" class="selection-count" aria-live="polite">0 records selected</p>
<label class="check"><input id="read-confirmation" type="checkbox"><span>I have reviewed the full content of the selected records.</span></label>
<label class="check"><input id="evaluation-approval" type="checkbox"><span>Allow these exact records to be used for evaluation with local Ollama. Evaluation only; no upload, training, or automatic installation.</span></label>
<div class="save-row"><button id="download-review" class="primary" type="button">Download review</button><span class="muted">A local JSON file. Nothing is submitted.</span></div>
<p id="feedback" class="feedback" role="status" aria-live="polite"></p>
<details class="review-preview"><summary>Inspect the review file</summary><pre id="review-json">Your saved review will appear here.</pre></details></section>
<footer><span>Release readiness: not assessed.</span><span id="packet-digest"></span></footer></main></div>
<noscript><p>This review page needs JavaScript for local record selection. No network access is used.</p></noscript>
<script id="audit-packet" type="application/json">{data}</script><script>{script}</script></body></html>
"""
