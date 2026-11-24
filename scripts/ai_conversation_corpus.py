#!/usr/bin/env python3
"""Normalize local AI conversation exports into private, redacted JSONL.

The output is deliberately an untrusted corpus artifact, not Company OS memory.
Every event retains provider provenance while credential-shaped values, personal
contact details, identity numbers and local home paths are redacted before the
record is written.
"""

import argparse
import hashlib
import json
import os
import re
import sys
from collections import Counter
from contextlib import contextmanager
from datetime import datetime, timezone
from pathlib import Path


SCHEMA_VERSION = "hsm.ai_conversation.v1"
ADAPTER_VERSION = "6"
REDACTED = "[redacted]"
UNTRUSTED = "untrusted_corpus"

SENSITIVE_KEYS = {
    "accesstoken",
    "apikey",
    "authorization",
    "bearertoken",
    "clientsecret",
    "cookie",
    "cookieheader",
    "credential",
    "databasepassword",
    "idtoken",
    "oauth_token",
    "password",
    "passwordhash",
    "passwd",
    "privatekey",
    "refreshtoken",
    "secret",
    "secretaccesskey",
    "sessionkey",
    "signingsecret",
    "webhooksecret",
}

# A name ends in one of these words when its value is a credential. The text rule
# and the dictionary-key rule share it so they cannot drift apart. A bare `_key`
# ending is not here: primary_key, sort_key and cache_key are ordinary settings.
CREDENTIAL_NAME = (
    r"(?:api[_-]?key|secret[_-]?(?:access[_-]?)?key(?:[_-]?base)?|private[_-]?key"
    r"|(?:encryption|signing|master|session)[_-]?key|password[_-]?(?:hash|digest)"
    r"|token|secret|password|passwd)"
)
CREDENTIAL_KEY_NAME = re.compile(r"(?i)" + CREDENTIAL_NAME + r"$")

SECRET_PATTERNS = (
    (
        "private_key",
        # Tool output is often cut before the END line. Without one, take the header
        # and the base64 lines after it (newlines may be JSON-escaped).
        re.compile(
            r"-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY(?: BLOCK)?-----"
            r"(?:.*?-----END (?:[A-Z0-9]+ )*PRIVATE KEY(?: BLOCK)?-----"
            r"|(?:(?:\\[nr]|\s)+[A-Za-z0-9+/=]{16,})*)",
            re.DOTALL,
        ),
    ),
    (
        "url_credentials",
        re.compile(r"\b(https?|postgres|postgresql|mysql|mongodb)://([^\s/:@]+):([^\s/@]+)@"),
    ),
    (
        "credential_assignment",
        re.compile(
            # Quotes may be backslash-escaped when the text is JSON inside a string;
            # the value stops before an escaped closing quote.
            r"(?i)\b(\w*" + CREDENTIAL_NAME + r")"
            r"((?:\\*[\"'])?\s*[:=]\s*)((?:\\*[\"'])?)(?!\[redacted(?::[a-z_]+)?\])"
            r"((?:[^\s\"',}\]\\]|\\(?![\"'])){8,})"
        ),
    ),
    (
        "bearer_token",
        re.compile(
            r"(?i)(Bearer\s+)(?!\[redacted(?::[a-z_]+)?\])"
            r"[A-Za-z0-9._~+/-]{16,}={0,2}"
        ),
    ),
    ("openai_key", re.compile(r"\bsk-[A-Za-z0-9_-]{20,}\b")),
    (
        "github_token",
        re.compile(r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{20,}\b|\bgithub_pat_[A-Za-z0-9_]{20,}\b"),
    ),
    ("aws_access_key", re.compile(r"\b(?:AKIA|ASIA)[A-Z0-9]{16}\b")),
    ("slack_token", re.compile(r"\bxox[baprs]-[A-Za-z0-9-]{10,}\b")),
    ("google_api_key", re.compile(r"\bAIza[A-Za-z0-9_-]{30,}\b")),
    ("gitlab_token", re.compile(r"\bglpat-[A-Za-z0-9_-]{20,}\b")),
    (
        "stripe_key",
        re.compile(r"\b(?:[sr]k_(?:live|test)_[A-Za-z0-9]{16,}|whsec_[A-Za-z0-9]{24,})\b"),
    ),
    ("huggingface_token", re.compile(r"\bhf_[A-Za-z0-9]{30,}\b")),
    ("replicate_token", re.compile(r"\br8_[A-Za-z0-9]{30,}\b")),
    ("groq_key", re.compile(r"\bgsk_[A-Za-z0-9]{40,}\b")),
    ("xai_key", re.compile(r"\bxai-[A-Za-z0-9]{40,}\b")),
    ("perplexity_key", re.compile(r"\bpplx-[A-Za-z0-9]{40,}\b")),
    ("npm_token", re.compile(r"\bnpm_[A-Za-z0-9]{36}\b")),
    ("sendgrid_key", re.compile(r"\bSG\.[A-Za-z0-9_-]{22}\.[A-Za-z0-9_-]{43}\b")),
    (
        "supabase_token",
        re.compile(r"\b(?:sbp_[a-f0-9]{40}|sb_secret_[A-Za-z0-9_-]{20,})\b"),
    ),
    ("google_oauth_token", re.compile(r"\bya29\.[A-Za-z0-9_-]{30,}")),
    ("telegram_bot_token", re.compile(r"\b[0-9]{8,10}:AA[A-Za-z0-9_-]{33}\b")),
    (
        "jwt",
        re.compile(r"\beyJ[A-Za-z0-9_-]{16,}\.eyJ[A-Za-z0-9_-]{16,}\.[A-Za-z0-9_-]{16,}"),
    ),
)

# A literal every match of the rule must contain. A rule whose literals are all
# absent is skipped, which keeps the many prefix-shaped rules cheap on long text.
PATTERN_HINTS = {
    "private_key": ("PRIVATE KEY",),
    "url_credentials": ("://",),
    "openai_key": ("sk-",),
    "github_token": ("ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_"),
    "aws_access_key": ("AKIA", "ASIA"),
    "slack_token": ("xox",),
    "google_api_key": ("AIza",),
    "gitlab_token": ("glpat-",),
    "stripe_key": ("k_live_", "k_test_", "whsec_"),
    "huggingface_token": ("hf_",),
    "replicate_token": ("r8_",),
    "groq_key": ("gsk_",),
    "xai_key": ("xai-",),
    "perplexity_key": ("pplx-",),
    "npm_token": ("npm_",),
    "sendgrid_key": ("SG.",),
    "supabase_token": ("sbp_", "sb_secret_"),
    "google_oauth_token": ("ya29.",),
    "telegram_bot_token": (":AA",),
    "jwt": ("eyJ",),
}

# Addresses that name a machine, a placeholder or a file, not a person.
EMAIL_KEPT_LOCAL_PARTS = {"git", "noreply", "no-reply"}
EMAIL_KEPT_DOMAINS = {"example.com", "example.org", "example.net"}
EMAIL_KEPT_DOMAIN_SUFFIXES = (".local", ".test", ".example", ".invalid", ".localhost")
EMAIL_FILE_SUFFIXES = {"png", "jpg", "jpeg", "gif", "svg", "webp", "pdf", "js", "ts", "py", "json", "md"}
HAS_DIGIT = re.compile(r"[0-9]")


def email_is_personal(address):
    local, _, domain = address.lower().rpartition("@")
    if local in EMAIL_KEPT_LOCAL_PARTS or domain in EMAIL_KEPT_DOMAINS:
        return False
    if domain.endswith(EMAIL_KEPT_DOMAIN_SUFFIXES):
        return False
    return domain.rsplit(".", 1)[-1] not in EMAIL_FILE_SUFFIXES


def luhn_valid(text):
    total = 0
    for index, character in enumerate(reversed([c for c in text if c.isdigit()])):
        digit = int(character)
        if index % 2 == 1:
            digit = digit * 2 - 9 if digit > 4 else digit * 2
        total += digit
    return total % 10 == 0


# A number or code may follow a JSON-escaped newline or tab, where the "n" or "t"
# would otherwise read as the preceding word character.
AFTER_ESCAPED_SPACE = r"(?<=\\[nrt])"

# (label, pattern, accept). A match is redacted only when accept is None or returns true.
# Card and SIN shapes need a valid check digit, so most plain numbers are left alone.
PERSONAL_PATTERNS = (
    (
        "email",
        re.compile(
            r"(?<![A-Za-z0-9._%+-])[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+"
            r"(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,10}\b"
        ),
        email_is_personal,
    ),
    (
        "card_number",
        re.compile(
            r"(?:(?<![0-9A-Za-z])|" + AFTER_ESCAPED_SPACE + r")"
            r"(?:[3-6][0-9]{3}[ -][0-9]{4}[ -][0-9]{4}[ -][0-9]{4}"
            r"|4[0-9]{15}|5[1-5][0-9]{14})(?![0-9A-Za-z])"
        ),
        luhn_valid,
    ),
    (
        "phone",
        re.compile(
            r"(?:(?<![\w-])|" + AFTER_ESCAPED_SPACE + r")"
            r"(?:\+?1[ .-]?)?\(?[2-9][0-9]{2}\)?[ .-][0-9]{3}[ .-][0-9]{4}(?![\w-])"
        ),
        None,
    ),
    (
        "sin",
        re.compile(
            r"(?:(?<![\w-])|" + AFTER_ESCAPED_SPACE + r")"
            r"[1-79][0-9]{2}[ -][0-9]{3}[ -][0-9]{3}(?![\w-])"
        ),
        luhn_valid,
    ),
    (
        "postal_code",
        # The separator is required: without it, hex colours such as E0E0E0 match.
        re.compile(
            r"(?i)(?:\b|" + AFTER_ESCAPED_SPACE + r")"
            r"[ABCEGHJ-NPRSTVXY][0-9][ABCEGHJ-NPRSTV-Z][ -][0-9][ABCEGHJ-NPRSTV-Z][0-9]\b"
        ),
        None,
    ),
)


class RedactionReport:
    def __init__(self):
        self.counts = Counter()

    def add(self, label, count=1):
        self.counts[label] += count

    @property
    def total(self):
        return sum(self.counts.values())

    def as_dict(self):
        return {key: self.counts[key] for key in sorted(self.counts)}


def compact_key(key):
    return "".join(character.lower() for character in str(key) if character.isalnum())


def key_is_sensitive(key):
    compact = compact_key(key)
    if compact in SENSITIVE_KEYS:
        return True
    if compact.endswith(("accesstoken", "refreshtoken", "bearertoken", "clientsecret")):
        return True
    if compact.endswith(("privatekey", "secretkey", "credentialvalue", "apikeyvalue")):
        return True
    if compact.startswith("authorization"):
        return True
    return bool(CREDENTIAL_KEY_NAME.search(str(key)))


def redact_text(value, report, home_path=None):
    redacted = value
    if home_path:
        normalized_home = str(home_path).rstrip("/")
        if normalized_home and normalized_home in redacted:
            count = redacted.count(normalized_home)
            redacted = redacted.replace(normalized_home, "$HOME")
            report.add("home_path", count)

    for _pass in range(4):
        before = redacted
        for label, pattern in SECRET_PATTERNS:
            hints = PATTERN_HINTS.get(label)
            if hints and not any(hint in redacted for hint in hints):
                continue
            if label == "bearer_token":
                redacted, count = pattern.subn(r"\1[redacted]", redacted)
            elif label == "credential_assignment":
                redacted, count = pattern.subn(r"\1\2\3[redacted]", redacted)
            elif label == "url_credentials":
                redacted, count = pattern.subn(r"\1://[redacted]@[redacted]", redacted)
            else:
                redacted, count = pattern.subn("[redacted:{}]".format(label), redacted)
            if count:
                report.add(label, count)
        if redacted == before:
            break
    return redact_personal(redacted, report)


def redact_personal(text, report):
    if "@" not in text and not HAS_DIGIT.search(text):
        return text
    for label, pattern, accept in PERSONAL_PATTERNS:
        if label == "email" and "@" not in text:
            continue
        hits = 0

        def replace(match):
            nonlocal hits
            if accept is not None and not accept(match.group(0)):
                return match.group(0)
            hits += 1
            return "[redacted:{}]".format(label)

        text = pattern.sub(replace, text)
        if hits:
            report.add(label, hits)
    return text


def redact_value(value, report, home_path=None):
    if isinstance(value, dict):
        output = {}
        for key, child in value.items():
            if key_is_sensitive(key):
                if child not in (None, "", [], {}):
                    report.add("sensitive_key")
                output[key] = REDACTED
            else:
                output[key] = redact_value(child, report, home_path=home_path)
        return output
    if isinstance(value, list):
        return [redact_value(child, report, home_path=home_path) for child in value]
    if isinstance(value, str):
        return redact_text(value, report, home_path=home_path)
    return value


def hash_ref(prefix, value):
    if value in (None, ""):
        return None
    digest = hashlib.sha256(str(value).encode("utf-8", errors="replace")).hexdigest()[:24]
    return "{}_{}".format(prefix, digest)


def file_sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        while True:
            chunk = handle.read(1024 * 1024)
            if not chunk:
                break
            digest.update(chunk)
    return digest.hexdigest()


def normalize_timestamp(value):
    if value is None:
        return None
    if isinstance(value, (int, float)):
        seconds = value / 1000 if value > 10_000_000_000 else value
        try:
            return datetime.fromtimestamp(seconds, tz=timezone.utc).isoformat().replace("+00:00", "Z")
        except (OverflowError, OSError, ValueError):
            return str(value)
    return str(value)


def iter_json_array(path, chunk_size=1024 * 1024):
    """Incrementally decode a top-level JSON array using the standard library."""
    decoder = json.JSONDecoder()
    buffer = ""
    position = 0
    started = False
    complete = False

    with path.open("r", encoding="utf-8") as handle:
        eof = False
        while not complete:
            if not eof and (position >= len(buffer) or len(buffer) - position < chunk_size // 4):
                buffer = buffer[position:] + handle.read(chunk_size)
                position = 0
                eof = len(buffer) == 0 or handle.tell() == path.stat().st_size

            while position < len(buffer) and buffer[position].isspace():
                position += 1

            if not started:
                if position >= len(buffer):
                    if eof:
                        raise ValueError("empty JSON export")
                    continue
                if buffer[position] != "[":
                    raise ValueError("expected a top-level JSON array")
                position += 1
                started = True
                continue

            while position < len(buffer) and (buffer[position].isspace() or buffer[position] == ","):
                position += 1
            if position < len(buffer) and buffer[position] == "]":
                complete = True
                position += 1
                break
            if position >= len(buffer):
                if eof:
                    raise ValueError("unterminated JSON array")
                continue

            try:
                value, end = decoder.raw_decode(buffer, position)
            except json.JSONDecodeError:
                if eof:
                    raise
                buffer = buffer[position:] + handle.read(chunk_size)
                position = 0
                eof = handle.tell() == path.stat().st_size
                continue
            position = end
            yield value

    if not complete:
        raise ValueError("unterminated JSON array")


def event_record(kind, role, content, report, **fields):
    home_path = fields.pop("home_path", str(Path.home()))
    event = {
        "kind": kind,
        "role": role,
        "content": redact_value(content, report, home_path=home_path),
        "trust": UNTRUSTED,
    }
    timestamp = normalize_timestamp(fields.pop("timestamp", None))
    if timestamp is not None:
        event["timestamp"] = timestamp
    source_event_id = fields.pop("source_event_id", None)
    parent_event_id = fields.pop("parent_event_id", None)
    if source_event_id is not None:
        event["event_id"] = hash_ref("evt", source_event_id)
    if parent_event_id is not None:
        event["parent_event_id"] = hash_ref("evt", parent_event_id)
    model = fields.pop("model", None)
    if model:
        event["model"] = redact_text(str(model), report, home_path=home_path)
    metadata = {key: value for key, value in fields.items() if value not in (None, {}, [])}
    if metadata:
        event["metadata"] = redact_value(metadata, report, home_path=home_path)
    return event


def provenance(path, omitted=None, snapshot=None):
    exact_snapshot = snapshot or {}
    value = {
        "adapter_version": ADAPTER_VERSION,
        "input_file_ref": hash_ref("file", path.name),
        "input_suffix": path.suffix.lower(),
        "input_sha256": exact_snapshot.get("sha256") or file_sha256(path),
        "input_bytes_read": exact_snapshot.get("bytes_read", path.stat().st_size),
        "trust": UNTRUSTED,
    }
    if "stable" in exact_snapshot:
        value["source_stable_at_read"] = bool(exact_snapshot["stable"])
    if omitted:
        value["omitted_event_classes"] = {key: omitted[key] for key in sorted(omitted)}
    return value


def conversation_record(
    source,
    identifier,
    title,
    created_at,
    updated_at,
    events,
    path,
    report,
    omitted=None,
    snapshot=None,
):
    return {
        "schema_version": SCHEMA_VERSION,
        "source": source,
        "conversation_id": hash_ref("conv", identifier or path.stem),
        "title": redact_text(str(title), report, home_path=str(Path.home())) if title else None,
        "created_at": normalize_timestamp(created_at),
        "updated_at": normalize_timestamp(updated_at),
        "events": events,
        "provenance": provenance(path, omitted=omitted, snapshot=snapshot),
    }


def active_chatgpt_nodes(conversation):
    mapping = conversation.get("mapping") or {}
    current = conversation.get("current_node")
    if current and current in mapping:
        chain = []
        seen = set()
        while current and current in mapping and current not in seen:
            seen.add(current)
            node = mapping[current]
            chain.append(node)
            current = node.get("parent")
        chain.reverse()
        return [node for node in chain if node.get("message")]

    nodes = [node for node in mapping.values() if node.get("message")]
    return sorted(
        nodes,
        key=lambda node: (
            node.get("message", {}).get("create_time") or 0,
            str(node.get("id") or ""),
        ),
    )


def chatgpt_content(message):
    content = message.get("content") or {}
    parts = content.get("parts")
    if isinstance(parts, list):
        if len(parts) == 1:
            return parts[0]
        return parts
    if "text" in content:
        return content["text"]
    return content


def normalize_chatgpt(path, report):
    for conversation in iter_json_array(path):
        events = []
        for node in active_chatgpt_nodes(conversation):
            message = node.get("message") or {}
            author = message.get("author") or {}
            role = author.get("role") or "unknown"
            metadata = message.get("metadata") or {}
            events.append(
                event_record(
                    "message",
                    role,
                    chatgpt_content(message),
                    report,
                    timestamp=message.get("create_time"),
                    source_event_id=message.get("id") or node.get("id"),
                    parent_event_id=node.get("parent"),
                    model=metadata.get("model_slug"),
                    content_type=(message.get("content") or {}).get("content_type"),
                    status=message.get("status"),
                )
            )
        yield conversation_record(
            "chatgpt-export",
            conversation.get("id") or conversation.get("conversation_id"),
            conversation.get("title"),
            conversation.get("create_time"),
            conversation.get("update_time"),
            events,
            path,
            report,
        )


def minimized_attachments(attachments, report):
    output = []
    allowed = ("file_name", "filename", "file_size", "size", "file_type", "media_type", "created_at")
    for attachment in attachments or []:
        if not isinstance(attachment, dict):
            continue
        minimal = {key: attachment[key] for key in allowed if key in attachment}
        output.append(redact_value(minimal, report, home_path=str(Path.home())))
    return output


def claude_export_content(message):
    if message.get("text") not in (None, ""):
        return message["text"]
    content = message.get("content")
    if isinstance(content, list):
        texts = [block.get("text") for block in content if isinstance(block, dict) and block.get("text")]
        if len(texts) == 1:
            return texts[0]
        if texts:
            return texts
    return content or ""


def normalize_claude_export(path, report):
    for conversation in iter_json_array(path):
        messages = conversation.get("chat_messages") or conversation.get("messages") or []
        events = []
        for message in messages:
            sender = message.get("sender") or message.get("role") or "unknown"
            role = "user" if sender in ("human", "user") else sender
            attachments = minimized_attachments(
                message.get("attachments") or message.get("files"), report
            )
            events.append(
                event_record(
                    "message",
                    role,
                    claude_export_content(message),
                    report,
                    timestamp=message.get("created_at") or message.get("create_time"),
                    source_event_id=message.get("uuid") or message.get("id"),
                    parent_event_id=message.get("parent_uuid") or message.get("parent_id"),
                    model=message.get("model"),
                    attachments=attachments,
                )
            )
        yield conversation_record(
            "claude-export",
            conversation.get("uuid") or conversation.get("id"),
            conversation.get("name") or conversation.get("title"),
            conversation.get("created_at") or conversation.get("create_time"),
            conversation.get("updated_at") or conversation.get("update_time"),
            events,
            path,
            report,
        )


def source_files(path, pattern, exclude_agent=False):
    if path.is_file():
        return [path]
    files = sorted(
        candidate
        for candidate in path.rglob(pattern)
        if candidate.is_file() and not candidate.is_symlink()
    )
    if exclude_agent:
        files = [candidate for candidate in files if not candidate.name.startswith("agent-")]
    return files


@contextmanager
def jsonl_snapshot_reader(path, snapshot):
    flags = os.O_RDONLY
    if hasattr(os, "O_NOFOLLOW"):
        flags |= os.O_NOFOLLOW
    descriptor = os.open(str(path), flags)
    digest = hashlib.sha256()
    bytes_read = 0
    with os.fdopen(descriptor, "rb") as raw_handle:
        def decoded_lines():
            nonlocal bytes_read
            for raw_line in raw_handle:
                digest.update(raw_line)
                bytes_read += len(raw_line)
                yield raw_line.decode("utf-8")

        before = os.fstat(raw_handle.fileno())
        yield decoded_lines()
        after = os.fstat(raw_handle.fileno())
    snapshot.update(
        {
            "sha256": digest.hexdigest(),
            "bytes_read": bytes_read,
            "stable": (
                before.st_dev == after.st_dev
                and before.st_ino == after.st_ino
                and before.st_size == after.st_size == bytes_read
                and before.st_mtime_ns == after.st_mtime_ns
            ),
        }
    )


@contextmanager
def zstd_snapshot_reader(path, snapshot):
    """jsonl_snapshot_reader for a zstd-compressed JSONL file; digests the compressed bytes."""
    try:
        from compression import zstd
    except ImportError as error:
        raise RuntimeError("reading {} needs Python 3.14+ (compression.zstd)".format(path)) from error
    flags = os.O_RDONLY
    if hasattr(os, "O_NOFOLLOW"):
        flags |= os.O_NOFOLLOW
    descriptor = os.open(str(path), flags)
    with os.fdopen(descriptor, "rb") as raw_handle:
        before = os.fstat(raw_handle.fileno())
        compressed = raw_handle.read()
        after = os.fstat(raw_handle.fileno())
    snapshot.update(
        {
            "sha256": hashlib.sha256(compressed).hexdigest(),
            "bytes_read": len(compressed),
            "stable": (
                before.st_dev == after.st_dev
                and before.st_ino == after.st_ino
                and before.st_size == after.st_size == len(compressed)
                and before.st_mtime_ns == after.st_mtime_ns
            ),
        }
    )
    yield iter(zstd.decompress(compressed).decode("utf-8").splitlines(keepends=True))


# Claude Code stores harness-generated text as "user" rows: skill bodies and
# caveats (isMeta), compaction summaries, background-task results, system
# reminders, local command output, and interrupt markers. None of it is
# owner-authored, so it must not carry the user role that owner-only consumers
# trust.
CLAUDE_CODE_HARNESS_TEXT = re.compile(
    r"\s*(?:<(?:task-notification|system-reminder|local-command-stdout|local-command-stderr|"
    r"local-command-caveat|bash-stdout|bash-stderr)>|\[Request interrupted by user)"
)


# A Claude Code session that ran in a system temp folder was a script's throwaway run,
# such as an evaluation replaying the owner's prompts. A `claude -p` started from inside
# the Claude desktop app records the desktop's entrypoint, so the folder is the only sign.
# Claude Code names a project folder after its path with "/" and "." replaced by "-",
# which is the fallback when no row records a cwd.
TEMP_ROOTS = ("/tmp/", "/private/tmp/", "/var/folders/", "/private/var/folders/")
TEMP_PROJECT_FOLDERS = tuple(root.rstrip("/").replace("/", "-") + "-" for root in TEMP_ROOTS)


def claude_code_ran_in_temp_folder(cwd, project_folder):
    if cwd:
        return (str(cwd).rstrip("/") + "/").startswith(TEMP_ROOTS)
    return project_folder.startswith(TEMP_PROJECT_FOLDERS)


def claude_code_block_role(row, text):
    if row.get("type") != "user":
        return row.get("type")
    if row.get("isMeta") or row.get("isCompactSummary"):
        return "harness"
    if CLAUDE_CODE_HARNESS_TEXT.match(text):
        return "harness"
    return "user"


def normalize_claude_code_file(path, report):
    events = []
    omitted = Counter()
    identifier = path.stem
    created_at = None
    updated_at = None
    snapshot = {}
    cwd = None

    with jsonl_snapshot_reader(path, snapshot) as handle:
        for line in handle:
            try:
                row = json.loads(line)
            except json.JSONDecodeError:
                omitted["invalid_json"] += 1
                continue
            row_type = row.get("type")
            if row_type not in ("user", "assistant"):
                omitted[str(row_type or "unknown")] += 1
                continue
            identifier = row.get("sessionId") or identifier
            cwd = cwd or row.get("cwd")
            timestamp = row.get("timestamp")
            created_at = created_at or timestamp
            updated_at = timestamp or updated_at
            message = row.get("message") or {}
            model = message.get("model")
            content = message.get("content")
            blocks = content if isinstance(content, list) else [{"type": "text", "text": content}]
            for index, block in enumerate(blocks):
                if not isinstance(block, dict):
                    block = {"type": "text", "text": block}
                block_type = block.get("type") or "text"
                common = {
                    "timestamp": timestamp,
                    "source_event_id": "{}:{}".format(row.get("uuid") or len(events), index),
                    "parent_event_id": row.get("parentUuid"),
                    "model": model,
                }
                if block_type == "text":
                    text = block.get("text") or ""
                    role = claude_code_block_role(row, text)
                    events.append(event_record("message", role, text, report, **common))
                elif block_type == "thinking":
                    events.append(event_record("reasoning", "assistant", block.get("thinking") or block.get("text") or "", report, **common))
                elif block_type == "tool_use":
                    events.append(
                        event_record(
                            "tool_call",
                            "assistant",
                            block.get("input") or {},
                            report,
                            tool_name=block.get("name"),
                            call_id=hash_ref("call", block.get("id")),
                            **common
                        )
                    )
                elif block_type == "tool_result":
                    events.append(
                        event_record(
                            "tool_result",
                            "tool",
                            block.get("content") or "",
                            report,
                            call_id=hash_ref("call", block.get("tool_use_id")),
                            is_error=block.get("is_error"),
                            **common
                        )
                    )
                elif block_type == "image":
                    source = block.get("source")
                    events.append(
                        event_record(
                            "attachment",
                            row_type,
                            "[image omitted]",
                            report,
                            media_type=(
                                source.get("media_type")
                                if isinstance(source, dict)
                                else None
                            ),
                            **common
                        )
                    )
                    omitted["image_bytes"] += 1
                else:
                    omitted["content_block:{}".format(block_type)] += 1
    if not events:
        return None
    if claude_code_ran_in_temp_folder(cwd, path.parent.name):
        for event in events:  # still kept and searchable, but never trusted as the owner's
            if event["role"] == "user":
                event["role"] = "unverified_user"
    return conversation_record(
        "claude-code",
        identifier,
        None,
        created_at,
        updated_at,
        events,
        path,
        report,
        omitted=omitted,
        snapshot=snapshot,
    )


def normalize_claude_code(path, report):
    for candidate in source_files(path, "*.jsonl", exclude_agent=True):
        record = normalize_claude_code_file(candidate, report)
        if record:
            yield record


def codex_message_content(payload):
    blocks = payload.get("content") or []
    if not isinstance(blocks, list):
        return blocks
    texts = []
    for block in blocks:
        if isinstance(block, dict) and block.get("type") in ("input_text", "output_text", "text"):
            texts.append(block.get("text") or "")
        else:
            texts.append(block)
    if len(texts) == 1:
        return texts[0]
    return texts


# Codex injects context into user turns as separate content blocks. These
# openings were observed in rollouts and pi-brain exports from 2026-08 to 10.
CODEX_INJECTED_BLOCK = re.compile(
    r"\s*(?:<(?:environment_context|external_codex_apps_open_page|turn_aborted|"
    r"guardian_tool_descriptions|recommended_plugins|codex_internal_context|"
    r"in-app-browser-context|subagent_notification|skill|codex_delegation)\b"
    r"|# AGENTS\.md instructions|# Files (?:mentioned|pasted))"
)


def codex_user_parts(payload, subagent_thread):
    """Split a Codex user turn into (role, content, event-id suffix) parts.

    A subagent thread's user turns come from the parent agent or the approval
    reviewer, never the owner. In other threads, injected blocks are harness text.
    """
    if subagent_thread:
        return [("harness", codex_message_content(payload), "")]
    blocks = payload.get("content")
    if not isinstance(blocks, list):
        return [("user", codex_message_content(payload), "")]
    groups = {}
    for block in blocks:
        text = block.get("text") if isinstance(block, dict) else None
        injected = isinstance(text, str) and CODEX_INJECTED_BLOCK.match(text)
        groups.setdefault("harness" if injected else "user", []).append(block)
    if len(groups) == 1:
        return [(next(iter(groups)), codex_message_content(payload), "")]
    return [
        (role, codex_message_content({"content": group}), "" if role == "user" else ":harness")
        for role, group in groups.items()
    ]


def normalize_codex_file(path, report):
    events = []
    omitted = Counter()
    session_meta = {}
    subagent_thread = None
    created_at = None
    updated_at = None
    snapshot = {}
    reader = zstd_snapshot_reader if path.name.endswith(".zst") else jsonl_snapshot_reader

    with reader(path, snapshot) as handle:
        for line_number, line in enumerate(handle, 1):
            try:
                row = json.loads(line)
            except json.JSONDecodeError:
                omitted["invalid_json"] += 1
                continue
            row_type = row.get("type")
            payload = row.get("payload") or {}
            timestamp = row.get("timestamp")
            created_at = created_at or timestamp
            updated_at = timestamp or updated_at
            if row_type == "session_meta":
                # The first session_meta describes this thread; later ones are
                # replayed from the thread it forked from or was spawned by.
                if subagent_thread is None:
                    session_meta = payload
                    created_at = payload.get("timestamp") or created_at
                    source = payload.get("source")
                    subagent_thread = isinstance(source, dict) and "subagent" in source
                continue
            payload_type = payload.get("type")
            source_id = payload.get("id") or "{}:{}".format(path.name, line_number)

            if row_type == "event_msg" and payload_type == "user_message":
                events.append(
                    event_record(
                        "message",
                        "harness" if subagent_thread else "user",
                        payload.get("message") or "",
                        report,
                        timestamp=timestamp,
                        source_event_id=source_id,
                    )
                )
                continue
            if row_type == "response_item" and payload_type == "message" and payload.get("role") == "user":
                for role, content, suffix in codex_user_parts(payload, subagent_thread):
                    events.append(
                        event_record(
                            "message",
                            role,
                            content,
                            report,
                            timestamp=timestamp,
                            source_event_id=source_id + suffix,
                            phase=payload.get("phase"),
                        )
                    )
                continue
            if row_type == "response_item" and payload_type == "message":
                events.append(
                    event_record(
                        "message",
                        payload.get("role") or "assistant",
                        codex_message_content(payload),
                        report,
                        timestamp=timestamp,
                        source_event_id=source_id,
                        phase=payload.get("phase"),
                    )
                )
                continue
            if row_type == "response_item" and payload_type in (
                "custom_tool_call",
                "function_call",
                "web_search_call",
            ):
                content = payload.get("arguments")
                if content is None:
                    content = payload.get("input") or payload.get("query") or {}
                events.append(
                    event_record(
                        "tool_call",
                        "assistant",
                        content,
                        report,
                        timestamp=timestamp,
                        source_event_id=source_id,
                        tool_name=payload.get("name") or payload_type,
                        call_id=hash_ref("call", payload.get("call_id") or payload.get("id")),
                    )
                )
                continue
            if row_type == "response_item" and payload_type in (
                "custom_tool_call_output",
                "function_call_output",
                "tool_search_output",
            ):
                events.append(
                    event_record(
                        "tool_result",
                        "tool",
                        payload.get("output") or payload.get("result") or "",
                        report,
                        timestamp=timestamp,
                        source_event_id=source_id,
                        call_id=hash_ref("call", payload.get("call_id") or payload.get("id")),
                    )
                )
                continue
            if row_type == "response_item" and payload_type == "reasoning":
                omitted["reasoning"] += 1
                continue
            if payload_type in ("agent_message", "agent_reasoning", "token_count"):
                omitted["projection:{}".format(payload_type)] += 1
                continue
            omitted["{}:{}".format(row_type or "unknown", payload_type or "unknown")] += 1

    if not events:
        return None
    return conversation_record(
        "codex",
        session_meta.get("id") or path.stem,
        None,
        session_meta.get("timestamp") or created_at,
        updated_at,
        events,
        path,
        report,
        omitted=omitted,
        snapshot=snapshot,
    )


def normalize_codex(path, report):
    candidates = source_files(path, "rollout-*.jsonl")
    if not path.is_file():
        # Codex compresses older rollouts in place.
        candidates = sorted(candidates + source_files(path, "rollout-*.jsonl.zst"))
    for candidate in candidates:
        record = normalize_codex_file(candidate, report)
        if record:
            yield record


def normalize_omp_file(path, report):
    """Read native OMP/pi session trees without treating agent prompts as owner text."""
    events = []
    omitted = Counter()
    identifier, title, created_at, updated_at = path.stem, None, None, None
    snapshot = {}
    with jsonl_snapshot_reader(path, snapshot) as handle:
        for line_number, line in enumerate(handle, 1):
            try:
                row = json.loads(line)
            except json.JSONDecodeError:
                omitted["invalid_json"] += 1
                continue
            row_type = row.get("type")
            timestamp = row.get("timestamp")
            if row_type == "session":
                identifier = row.get("id") or identifier
                created_at = timestamp or created_at
                title = row.get("title") or title
                continue
            if row_type in ("title", "title_change"):
                title = row.get("title") or title
                continue
            if row_type in ("compaction", "branch_summary"):
                message = {"role": "harness", "content": row.get("summary") or row.get("shortSummary") or ""}
            elif row_type == "custom_message":
                message = {"role": "harness", "content": row.get("content"), "attribution": row.get("attribution")}
            elif row_type == "message":
                message = row.get("message") or {}
            elif row.get("recordType") == "message":
                # OMP's worker/reviewer fallback transcripts contain dispatched prompts.
                message = {**(row.get("message") or {}), "attribution": "agent"}
            elif row.get("recordType") == "stderr":
                message = {"role": "tool", "content": row.get("text") or ""}
            else:
                omitted[str(row_type or "unknown")] += 1
                continue
            role = message.get("role") or "unknown"
            if message.get("attribution") == "agent":
                role = "agent"
            elif message.get("synthetic"):
                role = "harness"
            elif role == "human":
                role = "user"
            elif role in ("toolResult", "tool-result"):
                role = "tool"
            created_at = created_at or timestamp or message.get("timestamp")
            updated_at = timestamp or message.get("timestamp") or updated_at
            content = message.get("content")
            blocks = content if isinstance(content, list) else [{"type": "text", "text": content}]
            for index, block in enumerate(blocks):
                if not isinstance(block, dict):
                    block = {"type": "text", "text": block}
                block_type = block.get("type") or "text"
                common = {
                    "timestamp": timestamp or message.get("timestamp"),
                    "source_event_id": "{}:{}".format(row.get("id") or line_number, index),
                    "parent_event_id": row.get("parentId"),
                    "model": message.get("model"),
                }
                if block_type == "image":
                    events.append(event_record("attachment", role, "[image omitted]", report, media_type=block.get("mimeType"), **common))
                    omitted["image_bytes"] += 1
                elif role == "tool":
                    events.append(event_record(
                        "tool_result", "tool", block.get("text") or "", report,
                        tool_name=message.get("toolName"),
                        call_id=hash_ref("call", message.get("toolCallId")),
                        is_error=message.get("isError"), **common,
                    ))
                elif block_type == "text":
                    events.append(event_record("message", role, block.get("text") or "", report, **common))
                elif block_type == "thinking":
                    events.append(event_record(
                        "reasoning", "assistant", block.get("thinking") or block.get("summary") or "", report, **common,
                    ))
                elif block_type == "toolCall":
                    events.append(event_record(
                        "tool_call", "assistant", block.get("arguments") or {}, report,
                        tool_name=block.get("name"), call_id=hash_ref("call", block.get("id")), **common,
                    ))
                else:
                    omitted[f"content_block:{block_type}"] += 1
    if not events:
        return None
    return conversation_record(
        "omp", identifier, title, created_at, updated_at, events, path, report,
        omitted=omitted, snapshot=snapshot,
    )


def normalize_omp(path, report):
    for candidate in source_files(path, "*.jsonl"):
        if candidate.name.startswith("._"):
            continue
        record = normalize_omp_file(candidate, report)
        if record:
            yield record


def normalize_pi_brain_file(path, report):
    """Stream @0xsero/pi-brain portable sessions into the canonical envelope."""
    flags = os.O_RDONLY
    if hasattr(os, "O_NOFOLLOW"):
        flags |= os.O_NOFOLLOW
    descriptor = os.open(str(path), flags)
    with os.fdopen(descriptor, "rb") as handle:
        before = os.fstat(handle.fileno())
        digest = hashlib.sha256()
        bytes_hashed = 0
        while True:
            chunk = handle.read(1024 * 1024)
            if not chunk:
                break
            digest.update(chunk)
            bytes_hashed += len(chunk)
        hashed = os.fstat(handle.fileno())
        if not (
            before.st_dev == hashed.st_dev
            and before.st_ino == hashed.st_ino
            and before.st_size == hashed.st_size == bytes_hashed
            and before.st_mtime_ns == hashed.st_mtime_ns
        ):
            raise ValueError("pi-brain source changed while hashing {}".format(path))

        snapshot = {
            "sha256": digest.hexdigest(),
            "bytes_read": bytes_hashed,
            "stable": True,
        }
        handle.seek(0)
        bytes_read = 0
        for line_number, raw_line in enumerate(handle, 1):
            bytes_read += len(raw_line)
            try:
                session = json.loads(raw_line.decode("utf-8"))
            except (UnicodeError, json.JSONDecodeError) as error:
                raise ValueError(
                    "invalid pi-brain JSONL at {}:{}".format(path, line_number)
                ) from error
            identifier = session.get("id")
            messages = session.get("messages")
            if not identifier or not isinstance(messages, list):
                raise ValueError(
                    "invalid pi-brain session at {}:{}".format(path, line_number)
                )
            events = []
            for message_index, message in enumerate(messages, 1):
                if not isinstance(message, dict):
                    raise ValueError(
                        "invalid pi-brain message at {}:{}:{}".format(
                            path, line_number, message_index
                        )
                    )
                role = message.get("role") or "unknown"
                common = {
                    "timestamp": message.get("timestamp"),
                    "source_event_id": "{}:{}".format(identifier, message_index),
                    "model": message.get("model"),
                }
                if role == "tool-result":
                    events.append(
                        event_record(
                            "tool_result",
                            "tool",
                            message.get("content") or "",
                            report,
                            call_id=hash_ref("call", message.get("toolCallId")),
                            **common,
                        )
                    )
                elif message.get("toolName") or message.get("toolCallId"):
                    events.append(
                        event_record(
                            "tool_call",
                            role,
                            message.get("content") or "",
                            report,
                            tool_name=message.get("toolName") or "unknown",
                            call_id=hash_ref("call", message.get("toolCallId")),
                            **common,
                        )
                    )
                else:
                    # pi-brain exports Claude Code and Codex subagent threads as
                    # ordinary sessions and strips the file names, flags, and
                    # session metadata that tell them apart, so any "user" text
                    # may be a prompt an agent wrote. Owner text comes from the
                    # raw histories.
                    events.append(
                        event_record(
                            "message",
                            "unverified_user" if role in ("human", "user") else role,
                            message.get("content") or "",
                            report,
                            **common,
                        )
                    )
            timestamps = [
                message.get("timestamp")
                for message in messages
                if isinstance(message, dict) and message.get("timestamp") is not None
            ]
            source = re.sub(
                r"[^a-z0-9_-]+", "-", str(session.get("source") or "unknown").lower()
            )
            yield conversation_record(
                "pi-brain-{}".format(source),
                identifier,
                None,
                session.get("createdAt") or (timestamps[0] if timestamps else None),
                timestamps[-1] if timestamps else None,
                events,
                path,
                report,
                omitted={"project_path": 1} if session.get("projectPath") else None,
                snapshot=snapshot,
            )

        after = os.fstat(handle.fileno())
        if not (
            before.st_dev == after.st_dev
            and before.st_ino == after.st_ino
            and before.st_size == after.st_size == bytes_read
            and before.st_mtime_ns == after.st_mtime_ns
        ):
            raise ValueError("pi-brain source changed while parsing {}".format(path))


def normalize_pi_brain(path, report):
    for candidate in source_files(path, "sessions.jsonl"):
        yield from normalize_pi_brain_file(candidate, report)


NORMALIZERS = {
    "chatgpt": normalize_chatgpt,
    "claude-export": normalize_claude_export,
    "claude-code": normalize_claude_code,
    "codex": normalize_codex,
    "omp": normalize_omp,
    "pi-brain": normalize_pi_brain,
}


def normalize_source(source, input_path, report):
    path = Path(input_path)
    if not path.exists():
        raise FileNotFoundError(path)
    if path.is_symlink():
        raise ValueError("refusing symlink input {}".format(path))
    return NORMALIZERS[source](path, report)


def write_records_atomic(output_path, records, overwrite=False):
    output = Path(output_path)
    output.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    if output.exists() and not overwrite:
        raise FileExistsError("refusing to overwrite {}".format(output))
    if output.is_symlink():
        raise ValueError("refusing symlink output {}".format(output))
    temporary = output.with_name(".{}.tmp-{}".format(output.name, os.getpid()))
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL
    descriptor = os.open(str(temporary), flags, 0o600)
    try:
        with os.fdopen(descriptor, "w", encoding="utf-8") as handle:
            for record in records:
                handle.write(json.dumps(record, ensure_ascii=False, separators=(",", ":")))
                handle.write("\n")
            handle.flush()
            os.fsync(handle.fileno())
        os.chmod(temporary, 0o600)
        if output.exists() and not overwrite:
            raise FileExistsError("refusing to overwrite {}".format(output))
        os.replace(temporary, output)
    except Exception:
        try:
            temporary.unlink()
        except FileNotFoundError:
            pass
        raise


def scan_text(value):
    report = RedactionReport()
    revised = redact_text(value, report, home_path=None)
    if revised == value:
        return {}
    return report.as_dict()


def scan_file(path):
    findings = Counter()
    with Path(path).open("r", encoding="utf-8") as handle:
        for line in handle:
            try:
                value = json.loads(line)
            except json.JSONDecodeError:
                findings.update(scan_text(line))
                continue
            stack = [value]
            while stack:
                current = stack.pop()
                if isinstance(current, str):
                    findings.update(scan_text(current))
                elif isinstance(current, dict):
                    stack.extend(current.values())
                elif isinstance(current, list):
                    stack.extend(current)
    return {key: findings[key] for key in sorted(findings)}


def normalize_command(args):
    report = RedactionReport()
    counters = Counter()

    def counted_records():
        for record in normalize_source(args.source, Path(args.input), report):
            counters["records"] += 1
            counters["events"] += len(record.get("events") or [])
            if record.get("provenance", {}).get("source_stable_at_read") is False:
                counters["changing_sources"] += 1
            yield record

    write_records_atomic(Path(args.output), counted_records(), overwrite=args.overwrite)
    findings = scan_file(Path(args.output))
    mode = os.stat(args.output).st_mode & 0o777
    summary = {
        "ok": not findings and mode == 0o600,
        "source": args.source,
        "output": str(Path(args.output)),
        "records": counters["records"],
        "events": counters["events"],
        "changing_sources": counters["changing_sources"],
        "redactions": report.as_dict(),
        "redaction_total": report.total,
        "residual_findings": findings,
        "mode": "{:04o}".format(mode),
    }
    print(json.dumps(summary, sort_keys=True))
    return 0 if summary["ok"] else 1


def verify_command(args):
    findings = scan_file(Path(args.input))
    mode = os.stat(args.input).st_mode & 0o777
    summary = {
        "ok": not findings and mode == 0o600,
        "input": str(Path(args.input)),
        "residual_findings": findings,
        "mode": "{:04o}".format(mode),
    }
    print(json.dumps(summary, sort_keys=True))
    return 0 if summary["ok"] else 1


def build_parser():
    parser = argparse.ArgumentParser(description=__doc__)
    subparsers = parser.add_subparsers(dest="command", required=True)

    normalize = subparsers.add_parser("normalize", help="normalize and redact one source")
    normalize.add_argument("--source", choices=sorted(NORMALIZERS), required=True)
    normalize.add_argument("--input", required=True)
    normalize.add_argument("--output", required=True)
    normalize.add_argument("--overwrite", action="store_true")
    normalize.set_defaults(handler=normalize_command)

    verify = subparsers.add_parser("verify", help="scan a normalized JSONL artifact")
    verify.add_argument("--input", required=True)
    verify.set_defaults(handler=verify_command)
    return parser


def main(argv=None):
    parser = build_parser()
    args = parser.parse_args(argv)
    try:
        return args.handler(args)
    except (FileExistsError, FileNotFoundError, ValueError, json.JSONDecodeError) as error:
        print("error: {}".format(error), file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
