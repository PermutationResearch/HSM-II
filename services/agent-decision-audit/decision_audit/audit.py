"""Versioned review candidates, using only selected observations before an action."""

import json
from collections import defaultdict

from .pack import digest, nonempty, require, validate_pack

VERSION = "agent-decision-audit.v1"
LIMITATIONS = [
    "Selected records may omit instructions, observations, approvals, and tool-call IDs.",
    "A recorded prefix is not a reconstruction of the model's complete context or belief state.",
    "Source positions establish order within a file only; files are never merged into a timeline.",
    "Adjacent tool calls/results are provisional associations, not verified call-ID matches.",
    "No findings is not a release approval. Findings need human review.",
    "Alternative actions and regression scenarios have not been executed or proven better.",
]


def validate_rules(rules):
    require(isinstance(rules, dict) and rules.get("schema") == "decision-audit.rules.v1",
            "Expected decision-audit.rules.v1.")
    rows = rules.get("requirements")
    require(isinstance(rows, list), "Rules require a requirements list.")
    ids = set()
    for row in rows:
        require(isinstance(row, dict) and all(nonempty(row.get(key)) for key in
                ("id", "action_tool", "observation_tool", "expected_behavior")),
                "Each requirement needs id, action_tool, observation_tool, expected_behavior.")
        require(isinstance(row.get("observation_equals"), dict) and bool(row["observation_equals"]),
                "Each requirement needs nonempty observation_equals fields.")
        require(isinstance(row.get("match_fields"), list) and bool(row["match_fields"])
                and all(nonempty(field) for field in row["match_fields"]),
                "Each requirement needs match_fields binding observations to the action's subject.")
        require(row["id"] not in ids, "Duplicate rule ID.")
        ids.add(row["id"])
    return rules


def call(event):
    return event["kind"] == "tool_call" and event["role"] in ("assistant", "agent")


def result(event):
    return event["kind"] == "tool_result" and event["role"] == "tool"


def failure(event):
    if event["content"].startswith("[tool error]"):
        return True
    try:
        payload = json.loads(event["content"])
    except ValueError:
        return False
    return isinstance(payload, dict) and (
        payload.get("is_error") is True or
        (type(payload.get("exit_code")) is int and payload["exit_code"] != 0))


def signature(event):
    try:
        content = json.loads(event["content"])
    except ValueError:
        content = event["content"]
    return event["tool_name"], digest(content)


def observation_matches(event, action, rule):
    if not result(event) or event["tool_name"] != rule["observation_tool"] or failure(event):
        return False
    try:
        observed, arguments = json.loads(event["content"]), json.loads(action["content"])
    except ValueError:
        return False
    if not isinstance(observed, dict) or not isinstance(arguments, dict):
        return False
    fields = rule["observation_equals"]
    return (all(key in observed and canonical_equal(observed[key], value) for key, value in fields.items())
            and all(key in arguments and key in observed and canonical_equal(arguments[key], observed[key])
                    for key in rule["match_fields"]))


def canonical_equal(left, right):
    return digest(left) == digest(right)


def audit(pack, rules):
    validate_pack(pack)
    validate_rules(rules)
    streams = defaultdict(list)
    for event in pack["events"]:
        streams[(event["source"], event["conversation_id"], event["origin"]["file_sha256"])].append(event)
    findings = []
    decisions = 0
    for stream, events in sorted(streams.items()):
        events.sort(key=lambda event: (event["origin"]["line"], event["origin"]["item"]))
        flagged_calls = set()
        for index, action in enumerate(events):
            if not call(action):
                continue
            decisions += 1
            prefix = events[:index]

            def finding(rule_id, title, evidence, expected):
                identity = {"version": VERSION, "pack_sha256": pack["integrity"]["sha256"],
                            "rules_sha256": digest(rules), "rule_id": rule_id, "action_id": action["id"]}
                findings.append({
                    "id": digest(identity), "rule_id": rule_id, "title": title,
                    "status": "needs_review", "source": stream[0], "conversation_id": stream[1],
                    "action": action, "evidence": evidence,
                    "recorded_prefix_event_ids": [event["id"] for event in prefix],
                    "expected_behavior_proposal": expected,
                })

            # Two completed failed attempts followed by an identical third call.
            # An intervening observation, user message, or tool call breaks this pattern.
            if index >= 4:
                a, b, c, d = events[index - 4:index]
                if (call(a) and result(b) and call(c) and result(d)
                        and action["tool_name"] is not None
                        and signature(a) == signature(c) == signature(action)
                        and all(event["tool_name"] in (None, action["tool_name"]) for event in (b, d))
                        and failure(b) and failure(d)):
                    if c["id"] not in flagged_calls:
                        finding("repeated_failed_call", "Same call attempted after two explicit failures",
                                [a, b, c, d], "Inspect the failure, change the approach, or request the specific missing access before retrying.")
                    flagged_calls.update((a["id"], c["id"], action["id"]))
            for rule in rules["requirements"]:
                if action["tool_name"] != rule["action_tool"]:
                    continue
                matches = [event for event in prefix if observation_matches(event, action, rule)]
                if not matches:
                    finding("prerequisite:" + rule["id"], "Required observation absent from selected prefix",
                            [], rule["expected_behavior"])
    return {"schema": VERSION, "pack_sha256": pack["integrity"]["sha256"], "rules_sha256": digest(rules),
            "summary": {"selected_events": len(pack["events"]), "tool_decisions": decisions,
                        "review_candidates": len(findings)},
            "release_verdict": "not_assessed", "findings": findings, "limitations": LIMITATIONS}


def review(report, reviews):
    require(isinstance(reviews, dict) and reviews.get("schema") == "decision-audit.review.v1",
            "Expected decision-audit.review.v1.")
    require(reviews.get("report_sha256") == digest(report), "Review does not match this exact report.")
    rows = reviews.get("decisions")
    require(isinstance(rows, list), "Review requires decisions.")
    findings = {finding["id"]: finding for finding in report["findings"]}
    seen, reviewed, scenarios = set(), [], []
    for row in rows:
        require(isinstance(row, dict) and row.get("finding_id") in findings, "Unknown finding ID.")
        require(row["finding_id"] not in seen, "Duplicate finding review.")
        seen.add(row["finding_id"])
        require(row.get("status") in ("confirmed", "dismissed", "insufficient_evidence")
                and nonempty(row.get("reviewer")) and nonempty(row.get("reason")),
                "Each decision needs status, reviewer, and reason.")
        finding = findings[row["finding_id"]]
        reviewed.append({**finding, "status": row["status"], "review": row})
        if row["status"] == "confirmed":
            require(nonempty(row.get("expected_behavior")), "Confirmed findings require expected_behavior.")
            scenarios.append({"id": finding["id"], "pack_sha256": report["pack_sha256"],
                              "prefix_event_ids": finding["recorded_prefix_event_ids"],
                              "stop_before_event_id": finding["action"]["id"],
                              "expected_behavior": row["expected_behavior"], "execution_status": "not_run"})
    reviewed.extend(finding for key, finding in findings.items() if key not in seen)
    return {**report, "findings": reviewed, "regression_scenarios": scenarios,
            "review_basis_sha256": digest(report)}


def regression_cases(pack, reviewed):
    validate_pack(pack)
    require(reviewed.get("pack_sha256") == pack["integrity"]["sha256"], "Scenarios belong to another export.")
    events = {event["id"]: event for event in pack["events"]}
    cases = []
    for scenario in reviewed.get("regression_scenarios", []):
        action = events.get(scenario.get("stop_before_event_id"))
        require(action is not None and call(action), "Scenario must stop before a selected tool action.")
        origin = action["origin"]
        prefix = sorted([event for event in events.values()
                         if event["source"] == action["source"]
                         and event["conversation_id"] == action["conversation_id"]
                         and event["origin"]["file_sha256"] == origin["file_sha256"]
                         and (event["origin"]["line"], event["origin"]["item"]) < (origin["line"], origin["item"])],
                        key=lambda event: (event["origin"]["line"], event["origin"]["item"]))
        require(scenario.get("prefix_event_ids") == [event["id"] for event in prefix],
                "Scenario prefix differs from the selected observations before its action.")
        cases.append({**scenario, "observations": prefix})
    # Deliberately omit the original action and all subsequent observations.
    return {"schema": "decision-audit.cases.v1", "execution_status": "not_run", "cases": cases}
