"""Read Agent-me's portable selected export; never discover private histories."""

import hashlib
import json
from collections import Counter


class AuditError(ValueError):
    """An input cannot support the requested audit."""


def canonical(value):
    # Agent-me sorts object keys as JavaScript UTF-16 strings.
    if isinstance(value, dict):
        keys = sorted(value, key=lambda key: key.encode("utf-16-be"))
        return "{" + ",".join(canonical(key) + ":" + canonical(value[key]) for key in keys) + "}"
    if isinstance(value, list):
        return "[" + ",".join(canonical(item) for item in value) + "]"
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"), allow_nan=False)


def digest(value):
    return hashlib.sha256(canonical(value).encode()).hexdigest()


def json_equal(left, right):
    """Whether two JSON values are the same value: 50 equals 50.0, and true does not equal 1.

    A digest compares text, where 50 and 50.0 differ; use it for artifacts, not for values.
    """
    if isinstance(left, bool) or isinstance(right, bool):
        return isinstance(left, bool) and isinstance(right, bool) and left == right
    if isinstance(left, (int, float)) and isinstance(right, (int, float)):
        return left == right
    if isinstance(left, dict) and isinstance(right, dict):
        return left.keys() == right.keys() and all(json_equal(left[key], right[key]) for key in left)
    if isinstance(left, list) and isinstance(right, list):
        return len(left) == len(right) and all(json_equal(a, b) for a, b in zip(left, right))
    return type(left) is type(right) and left == right


def require(condition, message):
    if not condition:
        raise AuditError(message)


def nonempty(value):
    return isinstance(value, str) and bool(value.strip())


def validate_pack(pack):
    require(isinstance(pack, dict), "Expected an Agent-me trace-pack object.")
    require(pack.get("schema") == "agent-me.trace-pack.v1", "Unsupported trace-pack version.")
    privacy = pack.get("privacy", {})
    require(isinstance(privacy, dict) and privacy.get("manual_review_confirmed") is True
            and privacy.get("automatic_redaction") is True and privacy.get("attachments_included") is False,
            "Use a reviewed, redacted Agent-me export without attachments.")
    require(pack.get("intent") in ("personal_export", "sale_offer"), "Unsupported export intent.")
    if pack["intent"] == "sale_offer":
        offer = pack.get("offer")
        require(isinstance(offer, dict) and "evaluation" in offer.get("requested_uses", []),
                "This sale-offer export does not permit evaluation.")
    else:
        require(pack.get("offer") is None, "Personal exports cannot contain a sale offer.")
    integrity = pack.get("integrity", {})
    require(isinstance(integrity, dict) and integrity.get("algorithm") == "sha256",
            "Missing SHA-256 integrity record.")
    body = {key: value for key, value in pack.items() if key != "integrity"}
    require(digest(body) == integrity.get("sha256"), "Trace-pack hash mismatch.")
    events = pack.get("events")
    require(isinstance(events, list) and bool(events), "The export has no selected events.")
    ids, positions, files, sources, conversations = set(), set(), Counter(), Counter(), set()
    for event in events:
        require(isinstance(event, dict), "Invalid event object.")
        for key in ("id", "source", "conversation_id", "kind", "role", "content"):
            require(nonempty(event.get(key)), f"Event requires {key}.")
        require(event["id"] not in ids, "Duplicate event ID.")
        ids.add(event["id"])
        require(event.get("trust") == "untrusted_trace" and event.get("instruction_authority") == "none",
                "Trace events must remain untrusted evidence.")
        require(hashlib.sha256(event["content"].encode()).hexdigest() == event.get("content_sha256"),
                "Event content hash mismatch.")
        require(event.get("tool_name") is None or nonempty(event["tool_name"]), "Invalid tool name.")
        origin = event.get("origin", {})
        require(isinstance(origin, dict) and nonempty(origin.get("file_sha256")), "Missing source origin.")
        require(type(origin.get("line")) is int and origin["line"] >= 1
                and type(origin.get("item")) is int and origin["item"] >= 0, "Invalid source position.")
        position = (origin["file_sha256"], origin["line"], origin["item"])
        require(position not in positions, "Duplicate source position makes ordering ambiguous.")
        positions.add(position)
        files[origin["file_sha256"]] += 1
        sources[event["source"]] += 1
        conversations.add((event["source"], event["conversation_id"]))
    declared = pack.get("files")
    require(isinstance(declared, list) and all(isinstance(file, dict) for file in declared),
            "Missing source-file manifest.")
    require(len({file.get("sha256") for file in declared}) == len(declared)
            and {file.get("sha256"): file.get("selected_events") for file in declared} == dict(files),
            "Source-file counts do not match selected events.")
    require(pack.get("selection") == {"events": len(events), "conversations": len(conversations),
                                      "sources": dict(sources)}, "Selection counts do not match events.")
    return pack


def load_json(path):
    try:
        with open(path, encoding="utf-8") as source:
            return json.load(source)
    except (OSError, ValueError) as error:
        raise AuditError(f"Cannot read JSON input: {error}") from error
