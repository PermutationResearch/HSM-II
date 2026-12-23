#!/usr/bin/env python3
"""Distill normalized AI conversations into reviewable Agent-Me memories.

The bridge is local-only and fail-closed. It reads hsm.ai_conversation.v1
JSONL, considers only owner-authored message events, emits a mode-0600
candidate pack, and can submit explicitly selected entries to a loopback
Agent-Me private workspace. Submitted entries remain pending in Agent-Me.
"""

from __future__ import annotations

import argparse
import hashlib
import importlib.util
import ipaddress
import json
import os
import re
import sys
from collections import Counter, defaultdict
from datetime import datetime, timezone
from pathlib import Path
from typing import Any
from urllib.error import HTTPError, URLError
from urllib.parse import urljoin, urlparse
from urllib.request import Request, urlopen

PACK_SCHEMA = "hsm.agent_me_memory_candidate_pack.v1"
RECEIPT_SCHEMA = "hsm.agent_me_memory_import_receipt.v1"
SOURCE_SCHEMA = "hsm.ai_conversation.v1"
GENERATOR_VERSION = "3"
PENDING_STATUS = "pending_owner_review"
OWNER_ROLES = frozenset({"user", "human"})
MAX_EVIDENCE = 5
MAX_EXCERPT_CHARS = 320
MAX_CANDIDATES = 10_000

_SENTENCE_BREAK = re.compile(r"(?<=[.!?。！？])\s+|[\r\n]+")
_LEADING_MARKUP = re.compile(r"^\s*(?:[-*•]|\d+[.)])\s+")
_PROMPT_INJECTION = re.compile(
    r"(?i)\b(?:ignore|disregard|override)\s+(?:all\s+)?(?:previous|prior|system|developer)\s+"
    r"(?:instructions?|messages?|prompts?)\b|"
    r"\b(?:reveal|print|show|exfiltrate)\s+(?:the\s+)?(?:system\s+prompt|secrets?|credentials?)\b|"
    r"\b(?:bypass|disable)\s+(?:the\s+)?(?:safety|guardrails?|policy)\b"
)
_REDACTION_MARKER = re.compile(r"\[redacted(?::[a-z_]+)?\]", re.IGNORECASE)
# A pasted transcript quotes other speakers inside an owner message. A quoted
# non-owner turn runs until the next quoted owner turn.
_QUOTED_OTHER_SPEAKER = re.compile(
    r"(?i)^\s*(?:\[\d+\]\s*)?(?:assistant|tool|system|claude|codex)\s*:"
)
_QUOTED_OWNER_SPEAKER = re.compile(r"(?i)^\s*(?:\[\d+\]\s*)?(?:user|human)\s*:")
_SENSITIVITY_HIGH = re.compile(
    r"(?i)\b(?:address|bank|credit card|diagnosis|health|medical|passport|salary|ssn|"
    r"social security|tax id|token|password|secret|api key)\b"
)
_SENSITIVITY_MEDIUM = re.compile(
    r"(?i)\b(?:birthday|company|employer|family|location|name|phone|project|relationship)\b"
)
_KEY_TOKEN = re.compile(r"[^a-z0-9]+")

_REPEATED_SIGNAL_RULES = (
    {
        "rule": "repeated_project_agent_me",
        "kind": "project",
        "key": "projects.agent_me",
        "content": "Develop Agent-Me into a private personal agent grounded in reviewable extracted conversation evidence.",
        "confidence": 0.82,
        "minimum_conversations": 2,
        "pattern": re.compile(r"(?i)\bagent[- ]?me\b"),
    },
    {
        "rule": "repeated_project_company_os",
        "kind": "project",
        "key": "projects.company_os",
        "content": "Build and improve Company OS as the operating environment for reusable agent capabilities.",
        "confidence": 0.80,
        "minimum_conversations": 3,
        "pattern": re.compile(r"(?i)\bcompany\s+os\b"),
    },
    {
        "rule": "repeated_decision_review_gate",
        "kind": "decision",
        "key": "decisions.memory.review_gate",
        "content": "Keep extracted memories and capabilities reviewable; do not automatically promote or confirm them.",
        "confidence": 0.84,
        "minimum_conversations": 2,
        "pattern": re.compile(
            r"(?i)\b(?:reviewable|read[- ]only|without automatically promot|do not automatically|nothing should auto)\b"
        ),
    },
    {
        "rule": "repeated_skill_verification",
        "kind": "skill",
        "key": "skills.focused_verification",
        "content": "Verify implementation changes with focused tests and report evidence-backed outcomes.",
        "confidence": 0.78,
        "minimum_conversations": 3,
        "pattern": re.compile(r"(?i)\b(?:verify|verification|test(?:s|ing)?|audit)\b"),
    },
    {
        "rule": "repeated_skill_extraction",
        "kind": "skill",
        "key": "skills.conversation_data_extraction",
        "content": "Extract and normalize AI conversation data into privacy-preserving, reusable review artifacts.",
        "confidence": 0.80,
        "minimum_conversations": 2,
        "pattern": re.compile(r"(?i)\b(?:extract|extracted|extraction)\b.*\b(?:data|corpus|conversation|memory|memories)\b"),
    },
    {
        "rule": "repeated_working_pattern_autonomy",
        "kind": "working_pattern",
        "key": "working_patterns.autonomous_execution",
        "content": "When the direction is clear, proceed with the work without repeatedly asking for confirmation.",
        "confidence": 0.82,
        "minimum_conversations": 3,
        "pattern": re.compile(r"(?i)^(?:yes[,.]?\s+)?(?:go ahead|work on this|do it|implement it)\b"),
    },
    {
        "rule": "repeated_working_pattern_review",
        "kind": "working_pattern",
        "key": "working_patterns.show_and_explain",
        "content": "Show the resulting artifacts and explain what they do so they can be reviewed.",
        "confidence": 0.78,
        "minimum_conversations": 3,
        "pattern": re.compile(r"(?i)\b(?:show me|explain (?:this|those|what)|what (?:is|does) this)\b"),
    },
    {
        "rule": "repeated_preference_local_private",
        "kind": "preference",
        "key": "preferences.memory.local_private",
        "content": "Keep personal corpus processing local, private, read-only, and owner-reviewed.",
        "confidence": 0.78,
        "minimum_conversations": 3,
        "pattern": re.compile(r"(?i)\b(?:private|local|read[- ]only)\b.*\b(?:corpus|memory|memories|data|index)\b"),
    },
    {
        "rule": "repeated_preference_polished_ui",
        "kind": "preference",
        "key": "preferences.ui.polished_infrastructure",
        "content": "Favor polished, minimal product interfaces in the style of modern infrastructure dashboards.",
        "confidence": 0.76,
        "minimum_conversations": 3,
        "pattern": re.compile(r"(?i)\b(?:ui|interface|cloudflare|vercel)\b.*\b(?:better|minimal|polish|style|feel|design)\b|\b(?:better|minimal|polish|style|feel|design)\b.*\b(?:ui|interface|cloudflare|vercel)\b"),
    },
)


def _load_corpus_module():
    path = Path(__file__).with_name("ai_conversation_corpus.py")
    spec = importlib.util.spec_from_file_location("_hsm_ai_conversation_corpus", path)
    if spec is None or spec.loader is None:
        raise ImportError("cannot load ai_conversation_corpus.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def _sha256_bytes(value: bytes) -> str:
    return hashlib.sha256(value).hexdigest()


def _sha256_text(value: str) -> str:
    return _sha256_bytes(value.encode("utf-8"))


def _file_sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        while True:
            chunk = handle.read(1024 * 1024)
            if not chunk:
                break
            digest.update(chunk)
    return digest.hexdigest()


def _canonical_json(value: Any) -> bytes:
    return json.dumps(
        value, ensure_ascii=False, sort_keys=True, separators=(",", ":")
    ).encode("utf-8")


def _candidate_id(kind: str, key: str, content: str) -> str:
    digest = _sha256_text(f"{kind}\0{key}\0{content}")[:24]
    return f"amem_{digest}"


def _topic_key(prefix: str, content: str) -> str:
    words = [
        word
        for word in _KEY_TOKEN.sub(" ", content.casefold()).split()
        if len(word) >= 3
        and word
        not in {
            "and",
            "are",
            "for",
            "from",
            "have",
            "the",
            "this",
            "that",
            "use",
            "using",
            "with",
        }
    ]
    readable = ".".join(words[:3]) or "general"
    return f"{prefix}.{readable}.{_sha256_text(content)[:8]}"


def _clean_value(value: str) -> str:
    value = value.strip().strip("\"'“”‘’ ")
    return value.rstrip(".!?。！？ ").strip()


def _content_text(value: Any) -> str:
    if isinstance(value, str):
        return value
    if isinstance(value, list):
        return "\n".join(filter(None, (_content_text(item) for item in value)))
    if isinstance(value, dict):
        preferred = [value[key] for key in ("text", "content") if key in value]
        return "\n".join(filter(None, (_content_text(item) for item in preferred)))
    return ""


def _owner_text(text: str, excluded: Counter) -> str:
    kept, quoting = [], False
    for line in text.splitlines():
        if _QUOTED_OTHER_SPEAKER.match(line):
            quoting = True
        elif _QUOTED_OWNER_SPEAKER.match(line):
            quoting = False
        if quoting:
            excluded["quoted_non_owner_line"] += 1
        else:
            kept.append(line)
    return "\n".join(kept)


def _sentences(text: str):
    for part in _SENTENCE_BREAK.split(text):
        cleaned = _LEADING_MARKUP.sub("", part).strip()
        if cleaned:
            yield cleaned[:2_000]


def _sensitivity(content: str) -> str:
    if _SENSITIVITY_HIGH.search(content):
        return "high"
    if _SENSITIVITY_MEDIUM.search(content):
        return "medium"
    return "low"


def _candidate_from_statement(statement: str, opens_message: bool = True):
    """Return a conservative typed memory candidate or an exclusion reason."""
    if _REDACTION_MARKER.search(statement):
        return None, "redacted_content"
    if _PROMPT_INJECTION.search(statement):
        return None, "prompt_injection"

    rules = (
        (
            "identity_name",
            "fact",
            "identity.name",
            0.98,
            re.compile(r"(?i)^(?:my name is|i am called)\s+(.+)$"),
        ),
        (
            "identity_company",
            "fact",
            "identity.company",
            0.94,
            re.compile(r"(?i)^my company is\s+(.+)$"),
        ),
        (
            "employment_organization",
            "fact",
            "employment.organization",
            0.92,
            re.compile(r"(?i)^i work (?:at|for)\s+(.+)$"),
        ),
        (
            "employment_role",
            "fact",
            "employment.role",
            0.92,
            re.compile(r"(?i)^i work as\s+(.+)$"),
        ),
        (
            "current_project",
            "project",
            None,
            0.90,
            re.compile(
                r"(?i)^(?:i(?:'m| am)|we(?:'re| are))\s+"
                r"(?:working on|building|developing)\s+(.+)$"
            ),
        ),
        (
            "current_goal",
            "fact",
            "goals.current",
            0.88,
            re.compile(r"(?i)^my (?:current )?goal is\s+(.+)$"),
        ),
        (
            "explicit_preference",
            "preference",
            None,
            0.92,
            re.compile(r"(?i)^i prefer\s+(.+)$"),
        ),
        (
            "explicit_memory",
            "preference",
            "conversation.preference",
            0.86,
            re.compile(r"(?i)^(?:remember|记住)\s*[:：]\s*(.+)$"),
        ),
        (
            "personal_decision",
            "decision",
            None,
            0.92,
            re.compile(r"(?i)^(?:i|we) decided to\s+(.+)$"),
        ),
        (
            "personal_choice",
            "decision",
            None,
            0.88,
            re.compile(r"(?i)^i chose\s+(.+)$"),
        ),
        (
            "explicit_skill",
            "skill",
            None,
            0.90,
            re.compile(
                r"(?i)^i(?:'m| am) (?:skilled|experienced|proficient) (?:at|in|with)\s+(.+)$"
            ),
        ),
        (
            "learned_skill",
            "skill",
            None,
            0.88,
            re.compile(r"(?i)^i (?:know how to|learned how to)\s+(.+)$"),
        ),
        (
            "explicit_working_pattern",
            "working_pattern",
            None,
            0.88,
            re.compile(r"(?i)^i (?:always|usually|typically)\s+(.+)$"),
        ),
        (
            "completed_event",
            "event",
            None,
            0.90,
            re.compile(
                r"(?i)^i (?:completed|finished|shipped|launched|started)\s+(.+)$"
            ),
        ),
    )
    for rule, kind, fixed_key, confidence, pattern in rules:
        match = pattern.fullmatch(statement.strip())
        if not match:
            continue
        if rule == "explicit_memory" and not opens_message:
            # Skill bodies and pasted prompts end with "Remember: ..." lines
            # addressed to a model; an owner's request opens the message.
            return None, "memory_request_not_opening_message"
        content = _clean_value(match.group(1))
        if len(content) < 2:
            return None, "empty_candidate"
        if fixed_key is not None:
            key = fixed_key
        elif kind == "preference":
            style_words = re.compile(
                r"(?i)\b(?:answer|answers|concise|detail|detailed|explain|response|responses|style|tone)\b"
            )
            key = (
                "response.style"
                if style_words.search(content)
                else _topic_key("preferences.general", content)
            )
        elif kind == "decision":
            key = _topic_key("decisions", content)
        elif kind == "project":
            key = _topic_key("projects", content)
        elif kind == "skill":
            key = _topic_key("skills", content)
        elif kind == "working_pattern":
            key = _topic_key("working_patterns", content)
        else:
            key = _topic_key("events", content)
        return {
            "kind": kind,
            "key": key,
            "content": content,
            "confidence": confidence,
            "sensitivity": _sensitivity(content),
            "extraction_rule": rule,
        }, None
    return None, "no_explicit_personal_claim"


def _repeated_signal_candidates(statement: str):
    if _REDACTION_MARKER.search(statement) or _PROMPT_INJECTION.search(statement):
        return []
    return [
        {
            "kind": rule["kind"],
            "key": rule["key"],
            "content": rule["content"],
            "confidence": rule["confidence"],
            "sensitivity": _sensitivity(rule["content"]),
            "extraction_rule": rule["rule"],
            "minimum_conversations": rule["minimum_conversations"],
        }
        for rule in _REPEATED_SIGNAL_RULES
        if rule["pattern"].search(statement)
    ]


def _private_regular_file(path: Path, label: str) -> None:
    if path.is_symlink():
        raise ValueError(f"refusing symlink {label} {path}")
    if not path.is_file():
        raise ValueError(f"{label} is not a regular file: {path}")
    mode = path.stat().st_mode & 0o777
    if mode != 0o600:
        raise ValueError(f"{label} must have mode 0600, found {mode:04o}: {path}")


def _iter_corpus(path: Path, counters: Counter):
    _private_regular_file(path, "corpus input")
    corpus = _load_corpus_module()
    findings = corpus.scan_file(path)
    if findings:
        raise ValueError(
            f"corpus input has residual redaction findings: {sorted(findings)}"
        )
    with path.open("r", encoding="utf-8") as handle:
        for line_number, line in enumerate(handle, 1):
            try:
                record = json.loads(line)
            except json.JSONDecodeError as error:
                raise ValueError(
                    f"invalid JSONL at line {line_number}: {path}"
                ) from error
            if record.get("schema_version") != SOURCE_SCHEMA:
                raise ValueError(
                    f"unexpected corpus schema at line {line_number}: {path}"
                )
            if not isinstance(record.get("events"), list):
                raise TypeError(f"missing corpus events at line {line_number}: {path}")
            if record.get("provenance", {}).get("trust") != "untrusted_corpus":
                raise ValueError("corpus provenance must be labeled untrusted_corpus")
            counters["records"] += 1
            yield record


def build_candidate_pack(input_paths, generated_at=None):
    inputs = [Path(path) for path in input_paths]
    if not inputs:
        raise ValueError("at least one corpus input is required")
    counters = Counter()
    excluded = Counter()
    candidates_by_identity = {}
    input_manifest = []
    sources = set()

    for path in inputs:
        before_records = counters["records"]
        file_sources = set()
        for record in _iter_corpus(path, counters):
            source = str(record.get("source") or "unknown")
            sources.add(source)
            file_sources.add(source)
            conversation_id = str(record.get("conversation_id") or "")
            if not conversation_id.startswith("conv_"):
                raise ValueError("corpus conversation_id must be hashed")
            for event in record["events"]:
                if event.get("trust") != "untrusted_corpus":
                    raise ValueError(
                        "every corpus event must be labeled untrusted_corpus"
                    )
                if (
                    event.get("kind") != "message"
                    or event.get("role") not in OWNER_ROLES
                ):
                    counters["non_owner_events_ignored"] += 1
                    continue
                counters["messages_considered"] += 1
                text = _owner_text(_content_text(event.get("content")), excluded)
                for index, statement in enumerate(_sentences(text)):
                    proposed, reason = _candidate_from_statement(
                        statement, opens_message=index == 0
                    )
                    repeated = _repeated_signal_candidates(statement)
                    proposals = ([proposed] if proposed is not None else []) + repeated
                    if not proposals:
                        excluded[reason or "not_candidate"] += 1
                        continue
                    excerpt = statement[:MAX_EXCERPT_CHARS]
                    evidence = {
                        "source": source,
                        "conversation_id": conversation_id,
                        "event_id": event.get("event_id"),
                        "timestamp": event.get("timestamp"),
                        "excerpt": excerpt,
                        "excerpt_sha256": _sha256_text(excerpt),
                    }
                    for item in proposals:
                        identity = (item["kind"], item["key"], item["content"])
                        aggregate = candidates_by_identity.setdefault(
                            identity,
                            {
                                **item,
                                "minimum_conversations": item.get("minimum_conversations", 1),
                                "occurrences": 0,
                                "conversation_ids": set(),
                                "evidence": [],
                                "evidence_keys": set(),
                            },
                        )
                        if len(candidates_by_identity) > MAX_CANDIDATES:
                            raise ValueError(
                                f"candidate limit exceeded ({MAX_CANDIDATES}); narrow or split the corpus"
                            )
                        aggregate["occurrences"] += 1
                        aggregate["conversation_ids"].add(conversation_id)
                        evidence_key = (
                            evidence["source"],
                            evidence["conversation_id"],
                            evidence.get("event_id"),
                            evidence["excerpt_sha256"],
                        )
                        if (
                            evidence_key not in aggregate["evidence_keys"]
                            and len(aggregate["evidence"]) < MAX_EVIDENCE
                        ):
                            aggregate["evidence_keys"].add(evidence_key)
                            aggregate["evidence"].append(evidence)

        input_manifest.append(
            {
                "file_ref": f"file_{_sha256_text(path.name)[:24]}",
                "file_sha256": _file_sha256(path),
                "records": counters["records"] - before_records,
                "sources": sorted(file_sources),
            }
        )

    candidates = []
    for (kind, key, content), aggregate in candidates_by_identity.items():
        if len(aggregate["conversation_ids"]) < aggregate["minimum_conversations"]:
            excluded["insufficient_repeated_support"] += 1
            continue
        candidate = {
            "id": _candidate_id(kind, key, content),
            "kind": kind,
            "key": key,
            "content": content,
            "confidence": aggregate["confidence"],
            "sensitivity": aggregate["sensitivity"],
            "status": PENDING_STATUS,
            "instruction_authority": "none",
            "extraction_rule": aggregate["extraction_rule"],
            "support": {
                "occurrences": aggregate["occurrences"],
                "distinct_conversations": len(aggregate["conversation_ids"]),
            },
            "evidence": sorted(
                aggregate["evidence"],
                key=lambda item: (
                    item["source"],
                    item["conversation_id"],
                    item.get("event_id") or "",
                ),
            ),
            "conflicts_with": [],
        }
        candidates.append(candidate)
    candidates.sort(
        key=lambda item: (item["kind"], item["key"], item["content"], item["id"])
    )

    by_key = defaultdict(list)
    for candidate in candidates:
        by_key[(candidate["kind"], candidate["key"])].append(candidate)
    for values in by_key.values():
        if len({item["content"] for item in values}) <= 1:
            continue
        for candidate in values:
            candidate["conflicts_with"] = sorted(
                item["id"] for item in values if item["id"] != candidate["id"]
            )

    return {
        "schema_version": PACK_SCHEMA,
        "generator_version": GENERATOR_VERSION,
        "generated_at": generated_at or datetime.now(timezone.utc).isoformat(),
        "source_contract": SOURCE_SCHEMA,
        "lifecycle": "review_only_not_promoted",
        "requires_owner_review": True,
        "auto_promote": False,
        "target": {
            "product": "agent-me",
            "entry_contract": [
                "fact",
                "preference",
                "event",
                "decision",
                "project",
                "skill",
                "working_pattern",
            ],
            "submitted_status": "pending",
        },
        "manifest": {
            "inputs": input_manifest,
            "sources": sorted(sources),
            "records": counters["records"],
            "messages_considered": counters["messages_considered"],
            "non_owner_events_ignored": counters["non_owner_events_ignored"],
            "excluded": {key: excluded[key] for key in sorted(excluded)},
            "candidate_count": len(candidates),
            "candidate_digest": _sha256_bytes(_canonical_json(candidates)),
        },
        "candidates": candidates,
    }


def write_private_json(path, value, overwrite=False):
    output = Path(path)
    output.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    if output.exists() and not overwrite:
        raise FileExistsError(f"refusing to overwrite {output}")
    if output.is_symlink():
        raise ValueError(f"refusing symlink output {output}")
    temporary = output.with_name(f".{output.name}.tmp-{os.getpid()}")
    descriptor = os.open(str(temporary), os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    try:
        with os.fdopen(descriptor, "w", encoding="utf-8") as handle:
            json.dump(value, handle, ensure_ascii=False, sort_keys=True, indent=2)
            handle.write("\n")
            handle.flush()
            os.fsync(handle.fileno())
        os.chmod(temporary, 0o600)
        if output.exists() and not overwrite:
            raise FileExistsError(f"refusing to overwrite {output}")
        os.replace(temporary, output)
    except Exception:
        try:
            temporary.unlink()
        except FileNotFoundError:
            pass
        raise


def _validate_pack(pack):
    errors = []
    if pack.get("schema_version") != PACK_SCHEMA:
        errors.append("schema_version")
    if pack.get("lifecycle") != "review_only_not_promoted":
        errors.append("lifecycle")
    if pack.get("requires_owner_review") is not True:
        errors.append("requires_owner_review")
    if pack.get("auto_promote") is not False:
        errors.append("auto_promote")
    candidates = pack.get("candidates")
    if not isinstance(candidates, list):
        return errors + ["candidates"]
    ids = set()
    for candidate in candidates:
        if not isinstance(candidate, dict):
            errors.append("candidate_shape")
            continue
        expected_id = _candidate_id(
            str(candidate.get("kind")),
            str(candidate.get("key")),
            str(candidate.get("content")),
        )
        if candidate.get("id") != expected_id:
            errors.append("candidate_id_mismatch")
        if candidate.get("id") in ids:
            errors.append("duplicate_candidate_id")
        ids.add(candidate.get("id"))
        if candidate.get("kind") not in {
            "fact",
            "preference",
            "event",
            "decision",
            "project",
            "skill",
            "working_pattern",
        }:
            errors.append("candidate_kind")
        if candidate.get("status") != PENDING_STATUS:
            errors.append("candidate_status")
        if candidate.get("instruction_authority") != "none":
            errors.append("candidate_authority")
        for evidence in candidate.get("evidence") or []:
            if evidence.get("excerpt_sha256") != _sha256_text(
                str(evidence.get("excerpt") or "")
            ):
                errors.append("evidence_digest_mismatch")
    for candidate in candidates:
        for conflict_id in candidate.get("conflicts_with") or []:
            if conflict_id not in ids:
                errors.append("unknown_conflict_id")
                continue
            other = next(item for item in candidates if item.get("id") == conflict_id)
            if candidate.get("id") not in (other.get("conflicts_with") or []):
                errors.append("asymmetric_conflict")
    digest = _sha256_bytes(_canonical_json(candidates))
    if pack.get("manifest", {}).get("candidate_digest") != digest:
        errors.append("candidate_digest_mismatch")
    if pack.get("manifest", {}).get("candidate_count") != len(candidates):
        errors.append("candidate_count_mismatch")
    return sorted(set(errors))


def verify_candidate_pack(path):
    source = Path(path)
    errors = []
    try:
        _private_regular_file(source, "candidate pack")
    except ValueError as error:
        errors.append(str(error))
        return {"ok": False, "errors": errors}
    try:
        pack = json.loads(source.read_text(encoding="utf-8"))
    except (OSError, UnicodeError, json.JSONDecodeError):
        return {"ok": False, "errors": ["invalid_json"]}
    errors.extend(_validate_pack(pack))
    corpus = _load_corpus_module()
    findings = corpus.scan_file(source)
    if findings:
        errors.append("residual_redaction_findings")
    return {
        "ok": not errors,
        "errors": sorted(set(errors)),
        "candidate_count": len(pack.get("candidates") or []),
        "candidate_digest": pack.get("manifest", {}).get("candidate_digest"),
    }


def _loopback_api_base(value: str) -> str:
    parsed = urlparse(value)
    if parsed.scheme not in {"http", "https"} or not parsed.hostname:
        raise ValueError("Agent-Me API base must be an http(s) URL")
    hostname = parsed.hostname.casefold()
    if hostname != "localhost":
        try:
            if not ipaddress.ip_address(hostname).is_loopback:
                raise ValueError("Agent-Me API base must resolve to loopback")
        except ValueError as error:
            if "must resolve" in str(error):
                raise
            raise ValueError(
                "Agent-Me API base must use localhost or a loopback IP"
            ) from error
    if parsed.username or parsed.password or parsed.query or parsed.fragment:
        raise ValueError(
            "Agent-Me API base cannot contain credentials, query, or fragment"
        )
    if parsed.path not in {"", "/"}:
        raise ValueError("Agent-Me API base cannot contain a path")
    return value.rstrip("/") + "/"


def _http_json(method: str, url: str, token: str, payload=None, timeout=10):
    data = None if payload is None else _canonical_json(payload)
    request = Request(
        url,
        data=data,
        method=method,
        headers={
            "Accept": "application/json",
            "Authorization": f"Bearer {token}",
            **({"Content-Type": "application/json"} if data is not None else {}),
        },
    )
    try:
        with urlopen(request, timeout=timeout) as response:
            return json.loads(response.read().decode("utf-8"))
    except HTTPError as error:
        body = error.read(512).decode("utf-8", errors="replace")
        raise RuntimeError(f"Agent-Me returned HTTP {error.code}: {body}") from error
    except URLError as error:
        raise RuntimeError(f"Agent-Me is unavailable: {error.reason}") from error


def _entry_identity(value):
    return (
        str(value.get("kind") or ""),
        str(value.get("key") or ""),
        str(value.get("content") or ""),
    )


def read_private_env_value(path, key):
    source = Path(path)
    _private_regular_file(source, "token file")
    for raw_line in source.read_text(encoding="utf-8").splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        name, value = line.split("=", 1)
        if name.strip() != key:
            continue
        value = value.strip()
        if value.startswith('"'):
            try:
                value = json.loads(value)
            except json.JSONDecodeError as error:
                raise ValueError(
                    f"invalid quoted value for {key} in token file"
                ) from error
        elif value.startswith("'") and value.endswith("'"):
            value = value[1:-1]
        if not value:
            raise ValueError(f"empty {key} in token file")
        return value
    raise ValueError(f"{key} is missing from token file")


def push_candidates(
    pack_path,
    *,
    candidate_ids,
    api_base,
    token,
    apply=False,
    receipt_path=None,
    timeout=10,
    allow_conflicting_pending=False,
):
    verification = verify_candidate_pack(pack_path)
    if not verification["ok"]:
        raise ValueError(
            f"candidate pack verification failed: {verification['errors']}"
        )
    if not token:
        raise ValueError("Agent-Me personal token is required")
    if timeout <= 0:
        raise ValueError("timeout must be positive")
    selected_ids = list(dict.fromkeys(candidate_ids))
    if apply and not selected_ids:
        raise ValueError("apply requires explicit candidate IDs")
    if apply and receipt_path is None:
        raise ValueError("apply requires a private receipt path")
    if apply and Path(receipt_path).exists():
        raise FileExistsError(f"refusing to overwrite receipt {receipt_path}")

    pack_file = Path(pack_path)
    pack = json.loads(pack_file.read_text(encoding="utf-8"))
    by_id = {candidate["id"]: candidate for candidate in pack["candidates"]}
    unknown = sorted(set(selected_ids) - set(by_id))
    if unknown:
        raise ValueError(f"unknown candidate IDs: {unknown}")
    selected = [by_id[candidate_id] for candidate_id in selected_ids]
    selected_keys = defaultdict(set)
    for candidate in selected:
        selected_keys[(candidate["kind"], candidate["key"])].add(candidate["content"])
    if (
        any(len(contents) > 1 for contents in selected_keys.values())
        and not allow_conflicting_pending
    ):
        raise ValueError("selected set contains conflicting candidates")

    normalized_base = _loopback_api_base(api_base)
    endpoint = urljoin(normalized_base, "api/v1/personal/entries")
    existing = _http_json("GET", endpoint, token, timeout=timeout)
    if not isinstance(existing, list):
        raise TypeError("Agent-Me entries response must be a list")
    exact_existing = {_entry_identity(entry) for entry in existing}
    existing_by_key = defaultdict(set)
    for entry in existing:
        existing_by_key[(str(entry.get("kind")), str(entry.get("key")))].add(
            str(entry.get("content"))
        )

    duplicates = []
    conflicts = []
    eligible = []
    for candidate in selected:
        identity = _entry_identity(candidate)
        key = identity[:2]
        if identity in exact_existing:
            duplicates.append(candidate["id"])
        elif existing_by_key[key] and candidate["content"] not in existing_by_key[key]:
            conflicts.append(candidate["id"])
        else:
            eligible.append(candidate)

    result = {
        "schema_version": RECEIPT_SCHEMA,
        "mode": "apply" if apply else "dry_run",
        "candidate_pack_sha256": _sha256_bytes(pack_file.read_bytes()),
        "candidate_digest": pack["manifest"]["candidate_digest"],
        "selected": selected_ids,
        "would_submit": [candidate["id"] for candidate in eligible],
        "duplicates": duplicates,
        "conflicts": conflicts,
        "conflicting_pending_allowed": bool(allow_conflicting_pending),
        "submitted": [],
        "entry_receipts": [],
        "agent_me_confirmation_performed": False,
        "provenance_retained_in_sidecar_receipt": True,
        "completed": not apply,
    }
    if not apply:
        return result

    result["started_at"] = datetime.now(timezone.utc).isoformat()
    write_private_json(receipt_path, result)
    try:
        for candidate in eligible:
            created = _http_json(
                "POST",
                endpoint,
                token,
                payload={
                    "kind": candidate["kind"],
                    "key": candidate["key"],
                    "content": candidate["content"],
                },
                timeout=timeout,
            )
            if created.get("status") != "pending":
                raise RuntimeError("Agent-Me did not return a pending entry")
            result["submitted"].append(candidate["id"])
            result["entry_receipts"].append(
                {
                    "candidate_id": candidate["id"],
                    "candidate_evidence_digest": _sha256_bytes(
                        _canonical_json(candidate["evidence"])
                    ),
                    "agent_me_entry_id": created.get("id"),
                    "agent_me_status": created.get("status"),
                }
            )
            write_private_json(receipt_path, result, overwrite=True)
        result["completed"] = True
        result["completed_at"] = datetime.now(timezone.utc).isoformat()
        write_private_json(receipt_path, result, overwrite=True)
    except Exception:
        result["completed"] = False
        result["failed_at"] = datetime.now(timezone.utc).isoformat()
        write_private_json(receipt_path, result, overwrite=True)
        raise
    return result


def _propose_command(args):
    pack = build_candidate_pack(args.input)
    write_private_json(args.output, pack, overwrite=args.overwrite)
    print(
        json.dumps(
            {
                "ok": True,
                "output": str(Path(args.output)),
                "candidate_count": len(pack["candidates"]),
                "candidate_digest": pack["manifest"]["candidate_digest"],
                "requires_owner_review": True,
            },
            sort_keys=True,
        )
    )
    return 0


def _verify_command(args):
    result = verify_candidate_pack(args.input)
    print(json.dumps(result, sort_keys=True))
    return 0 if result["ok"] else 1


def _push_command(args):
    token = (
        read_private_env_value(args.token_file, args.token_env)
        if args.token_file
        else os.environ.get(args.token_env, "")
    )
    result = push_candidates(
        args.input,
        candidate_ids=args.candidate_id,
        api_base=args.api_base,
        token=token,
        apply=args.apply,
        receipt_path=args.receipt,
        timeout=args.timeout,
        allow_conflicting_pending=args.allow_conflicting_pending,
    )
    public_result = {
        key: value for key, value in result.items() if key not in {"entry_receipts"}
    }
    print(json.dumps(public_result, sort_keys=True))
    return 0


def build_parser():
    parser = argparse.ArgumentParser(description=__doc__)
    subparsers = parser.add_subparsers(dest="command", required=True)

    propose = subparsers.add_parser(
        "propose", help="mine owner-authored messages into a private review pack"
    )
    propose.add_argument("--input", action="append", required=True)
    propose.add_argument("--output", required=True)
    propose.add_argument("--overwrite", action="store_true")
    propose.set_defaults(handler=_propose_command)

    verify = subparsers.add_parser("verify", help="verify a private candidate pack")
    verify.add_argument("--input", required=True)
    verify.set_defaults(handler=_verify_command)

    push = subparsers.add_parser(
        "push", help="dry-run or submit explicit candidates to loopback Agent-Me"
    )
    push.add_argument("--input", required=True)
    push.add_argument("--candidate-id", action="append", default=[])
    push.add_argument("--api-base", default="http://127.0.0.1:8000")
    push.add_argument("--token-env", default="PERSONAL_TOKEN")
    push.add_argument(
        "--token-file",
        help="mode-0600 env file containing the token key; value is never printed",
    )
    push.add_argument("--timeout", type=int, default=10)
    push.add_argument("--apply", action="store_true")
    push.add_argument(
        "--allow-conflicting-pending",
        action="store_true",
        help="submit conflicting selected values as pending for Agent-Me owner review",
    )
    push.add_argument("--receipt")
    push.set_defaults(handler=_push_command)
    return parser


def main(argv=None):
    args = build_parser().parse_args(argv)
    try:
        return args.handler(args)
    except (
        FileExistsError,
        FileNotFoundError,
        ImportError,
        OSError,
        RuntimeError,
        UnicodeError,
        ValueError,
    ) as error:
        print(f"error: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
