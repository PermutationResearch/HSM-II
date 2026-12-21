"""Read scoped saved work for Agent-Me without executing code or unpacking archives.

Text is preserved in full. Binary entries are a catalogue, not OCR or semantic
understanding. This deliberately does not traverse arbitrary LaCie backups,
repositories, caches, conversation stores, or credential/configuration stores.
"""

from __future__ import annotations

import hashlib
import json
import mimetypes
import os
import re
import tarfile
from collections import Counter
from pathlib import Path, PurePosixPath

import ai_conversation_corpus as corpus

ENV_CREDENTIAL = re.compile(
    r"(?i)\b(\w*(?:api[_-]?key|secret[_-]?(?:access[_-]?)?key|token|secret|password|passwd))"
    r"([\"']?\s*[:=]\s*)([\"']?)(?!\[redacted)([^\s\"',}\]]{8,})"
)

TEXT_SUFFIXES = frozenset({
    ".md", ".txt", ".html", ".htm", ".py", ".rs", ".ts", ".tsx",
    ".js", ".jsx", ".mjs", ".cjs", ".sh", ".bash", ".zsh", ".css",
    ".scss", ".diff", ".patch", ".sql", ".csv", ".svg", ".rst",
    ".toml", ".yaml", ".yml", ".xml", ".list",
    ".json", ".swift", ".c", ".h", ".cpp", ".hpp", ".go", ".rb", ".lua",
    ".tex", ".bib", ".vue", ".svelte", ".kt", ".kts", ".java", ".cs",
    ".zig", ".ipynb", ".ps1",
})
SKIP_DIRS = frozenset({
    ".git", "node_modules", "target", "build", "dist", "__pycache__",
    ".venv", "venv", ".cache", ".ruff_cache", ".pytest_cache", ".aws", ".ssh",
})
SECRET_NAMES = frozenset({
    "auth.json", "credentials.json", "credential.json", "config.json",
    "settings.json", "settings.local.json", "config.toml", "personal.env",
    "token.json", "tokens.json", "secrets.json",
    "id_rsa", "id_ed25519", ".npmrc", ".netrc",
})
CATALOG_PREFIXES = (
    "raw/claude-code/app-2026-09-11/plans/",
    "raw/claude-code/app-2026-09-11/memory/",
    "raw/claude-code/app-2026-09-11/tasks/",
    "raw/codex/app-2026-09-11/visualizations/",
    "raw/codex/app-2026-09-11/generated_images/",
    "raw/codex/app-2026-09-11/attachments/",
)


def _digest(value):
    return hashlib.sha256(value.encode("utf-8")).hexdigest()


def _excluded(path):
    return (
        any(part in SKIP_DIRS or part.startswith("._") for part in path.parts)
        or path.name.lower() in SECRET_NAMES
        or path.name.lower().startswith(".env")
        or path.suffix.lower() in {".key", ".pem", ".p12", ".pfx", ".sqlite", ".sqlite3", ".db", ".jsonl", ".zst", ".pyc"}
    )


def _is_text(path, tasks=False):
    return path.suffix.lower() in TEXT_SUFFIXES or (tasks and path.suffix.lower() == ".json") or (not path.suffix and path.parent.name == "bin") or path.name in {"Dockerfile", "Makefile", "check", "expect", "SHA256SUMS"}


def _walk(root, stats):
    if not root.is_dir() or root.is_symlink():
        stats["missing_or_symlink_roots"] += 1
        return
    for directory, dirs, files in os.walk(root, followlinks=False):
        dirs[:] = sorted(d for d in dirs if d not in SKIP_DIRS and not Path(directory, d).is_symlink() and not d.startswith("._"))
        for name in sorted(files):
            path = Path(directory, name)
            if path.is_symlink() or _excluded(path.relative_to(root)):
                stats["excluded_files"] += 1
                continue
            if path.is_file():
                yield path


def _binary_text(relative, origin, size, catalog=None):
    value = {
        "artifact": relative,
        "reference": origin,
        "size_bytes": size,
        "media_type": mimetypes.guess_type(relative)[0] or "application/octet-stream",
        "content_status": "Catalogue metadata only; binary contents were not interpreted or OCRed.",
    }
    if catalog:
        value["catalog_sha256"] = catalog.get("sha256")
        value["catalog_sources"] = catalog.get("sources", [])
    return json.dumps(value, ensure_ascii=False, sort_keys=True)


def _record(text, relative):
    text = corpus.redact_text(text, corpus.RedactionReport(), home_path=str(Path.home()))
    text = ENV_CREDENTIAL.sub(r"\1\2\3[redacted]", text)
    return {
        "schema_version": "hsm.ai_conversation.v1",
        "source": "saved-work",
        "conversation_id": "artifact_" + _digest("saved-work:" + text)[:24],
        "title": relative,
        "events": [
            {"kind": "artifact", "role": "document", "content": text, "trust": "untrusted_corpus"},
            {"kind": "artifact", "role": "document", "content": "Artifact path: " + relative, "trust": "untrusted_corpus"},
        ],
        "provenance": {"relative_path": relative, "trust": "untrusted_corpus", "instruction_authority": "none"},
    }


def _file_record(path, root, stats, tasks=False, markdown_only=False, catalog=None, catalogue_only=False):
    relative, origin = path.relative_to(root).as_posix(), str(path)
    if markdown_only and path.suffix.lower() != ".md":
        stats["excluded_non_markdown_memory"] += 1
        return None
    text = None
    if not catalogue_only and _is_text(path, tasks=tasks):
        try:
            text = path.read_bytes().decode("utf-8")
        except UnicodeDecodeError:
            pass
    if text is None:
        text = _binary_text(relative, origin, path.stat().st_size, catalog)
        stats["binary_catalogue_entries"] += 1
    else:
        stats["text_documents"] += 1
    return _record(text, relative), origin


def _tar_records(path, stats):
    with tarfile.open(path, "r|*") as archive:
        for member in archive:
            relative = PurePosixPath(member.name)
            if not member.isfile() or relative.is_absolute() or ".." in relative.parts or _excluded(relative):
                stats["excluded_tar_members"] += 1
                continue
            origin = str(path) + "::" + member.name
            text = None
            if _is_text(relative):
                handle = archive.extractfile(member)
                if handle:
                    with handle:
                        try:
                            text = handle.read().decode("utf-8")
                        except UnicodeDecodeError:
                            pass
            if text is None:
                text = _binary_text(member.name, origin, member.size)
                stats["binary_catalogue_entries"] += 1
            else:
                stats["text_documents"] += 1
            yield _record(text, member.name), origin


def iter_saved_work(home, lacie, vault, repo):
    """Yield ``(record, origin)``; duplicate text retains every distinct origin.

    A coverage record names exclusions and aggregate counts. Credentials,
    caches, symlinks and raw transcript/database files are excluded. Unknown
    binary formats remain discoverable by their original path and metadata.
    """
    home, lacie, vault, repo = map(Path, (home, lacie, vault, repo))
    stats = Counter()
    archive = lacie / "AI-Agent-Data-Archive-2026-09-11"
    roots = [(home / ".claude/plans", False, False), (home / ".claude/tasks", True, False),
             (home / ".claude/memory", False, True), (home / ".codex/memories", False, True),
             (home / ".codex/skills", False, False), (home / ".omp/agent/skills", False, False),
             (home / ".pi/agent/skills", False, False)]
    roots += [(home / name, False, False) for name in (".claude/skills", ".claude/agents", ".claude/commands", ".agents/skills")]
    roots += [(home / ".codex" / name, False, False) for name in ("visualizations", "generated_images", "attachments")]
    dictation_sources = {
        home / ".codex/dictation-history",
        archive / "Codex/dictation-history",
        vault / "raw/codex/app-2026-09-11/dictation-history",
    }
    roots += [(root, True, False) for root in sorted(dictation_sources)]
    blob_source = home / ".omp/agent/blobs"
    roots.append((blob_source, False, False))
    roots += [(home / name, False, name != ".omp/agent/custom-skills") for name in (".omp/agent/custom-skills", ".omp/agent/memory", ".omp/agent/memories") if (home / name).is_dir()]
    if (home / ".pi/agent/missions").is_dir():
        roots.append((home / ".pi/agent/missions", True, False))
    projects = home / ".claude/projects"
    if projects.is_dir():
        for directory, dirs, _ in os.walk(projects, followlinks=False):
            dirs[:] = [d for d in dirs if d not in SKIP_DIRS and not Path(directory, d).is_symlink()]
            if Path(directory).name == "memory":
                roots.append((Path(directory), False, True))
                dirs[:] = []
    roots += [(repo / name, False, False) for name in ("skills", ".agents/skills", ".claude/skills", ".claude/agents", ".claude/commands")]
    extension_source = repo / "tools/omp-extensions"
    roots.append((extension_source, False, False))
    roots += [(archive / "Claude" / name, name == "tasks", False) for name in ("plans", "memory", "tasks")]
    roots += [(archive / "Codex" / name, False, False) for name in ("visualizations", "generated_images", "attachments")]
    roots.append((lacie / "HearthOmpWIP", False, False))
    missing_roots = [str(root) for root, _, _ in roots if not root.is_dir() or root.is_symlink()]
    seen = set()

    def emit(pair):
        if pair is None:
            return None
        record, origin = pair
        key = (record["conversation_id"], origin)
        if key in seen:
            stats["repeated_origins_skipped"] += 1
            return None
        seen.add(key)
        stats["origin_entries"] += 1
        return record, origin

    for root, tasks, markdown_only in roots:
        for path in _walk(root, stats):
            if root == extension_source and (
                path.relative_to(root).parts[0] == "config" or not _is_text(path)
            ):
                stats["excluded_extension_non_source"] += 1
                continue
            try:
                if path.name == "untracked.tar.gz" and root.name == "HearthOmpWIP":
                    for pair in _tar_records(path, stats):
                        if item := emit(pair):
                            yield item
                elif item := emit(_file_record(
                    path, root, stats, tasks, markdown_only,
                    catalogue_only=root == blob_source or (
                        root in dictation_sources and path.suffix.lower() not in {".json", ".txt", ".md"}
                    ),
                )):
                    yield item
            except (OSError, tarfile.TarError) as error:
                stats["unreadable_sources"] += 1
                text = f"Saved-work source unavailable: {path}\nReason: {type(error).__name__}. Its contents were not imported."
                if item := emit((_record(text, path.name), str(path))):
                    yield item

    notes = home / ".omp/agent/papercuts.md"
    if notes.is_file() and not notes.is_symlink() and (item := emit(_file_record(notes, notes.parent, stats))):
        yield item

    catalog = vault / "CATALOG.json"
    if catalog.is_file():
        for relative, metadata in json.loads(catalog.read_text())["files"].items():
            rel = PurePosixPath(relative)
            if not relative.startswith(CATALOG_PREFIXES) or ".." in rel.parts or rel.is_absolute() or _excluded(rel):
                continue
            path = vault / relative
            if path.is_file() and not path.is_symlink():
                pair = _file_record(path, vault, stats, tasks="/tasks/" in relative, catalog=metadata)
            else:
                text = _binary_text(relative, str(path), metadata.get("size"), metadata)
                text += "\nCatalogued source is currently unavailable; its contents were not imported."
                stats["unavailable_catalogue_sources"] += 1
                pair = _record(text, relative), str(path)
            if item := emit(pair):
                yield item
    else:
        stats["missing_vault_catalogue"] += 1
    summary = (
        "Saved-work import coverage\n" + json.dumps(dict(stats), sort_keys=True)
        + "\nUnavailable or excluded symlink roots: " + json.dumps(missing_roots)
        + "\nText/code documents were imported in full from the configured skill, plan, memory and archived-artifact roots."
        + "\nBinary assets are catalogue references only; no OCR, image interpretation, PDF extraction or nested archive extraction was performed."
        + "\nCredential/configuration filenames, symlinks, build caches, raw conversations and databases were excluded."
        + "\nArbitrary LaCie project backups outside these scoped roots were not traversed."
        + "\nThe separate archive-rescue supplement follows; its records are not included in the counts above."
    )
    yield _record(summary, "Saved-work import coverage"), "saved-work:coverage"
    from agent_me_archive_rescue import iter_archive_rescue

    yield from iter_archive_rescue(home, lacie, vault, repo)
