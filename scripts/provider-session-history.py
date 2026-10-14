#!/usr/bin/env python3
"""Allocate private transcript storage after broker run-grant validation.

Each launch has its own directory and provenance manifest, so a retry never
truncates earlier work. Provider transcripts, however, live in one store per
company, provider and workspace that every launch links to: in Company OS
every chat turn is a separate run, and the desktop resumes the previous turn
by asking the provider to load that exact session id. A per-launch store made
every follow-up turn fail with "session not found" and drop its context.
Loading still happens only for an explicitly requested session id.
"""
import datetime
import hashlib
import json
import os
from pathlib import Path
import stat
import sys
import tempfile
import uuid


def private_directory(path):
    path.mkdir(mode=0o700, exist_ok=True)
    info = path.lstat()
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.getuid():
        raise ValueError(f"history directory must be an owned directory, not a symlink: {path}")
    path.chmod(0o700)


def session_store(home, company_id, provider, workspace):
    """The shared transcript store for one company, provider and workspace."""
    store = Path(home)
    workspace_key = hashlib.sha256(str(workspace).encode("utf-8")).hexdigest()[:24]
    for component in (".hsmii", "company-os", "sessions", company_id, provider, workspace_key):
        store /= component
        private_directory(store)
    return store


def allocate(home, company_id, run_id, provider, protocol, workspace):
    home = Path(home)
    if not home.is_absolute() or not home.is_dir():
        raise ValueError("provider history requires an absolute user home")
    # Keep path components bounded and independent of cwd or provider input.
    company_id = str(uuid.UUID(company_id))
    run_id = str(uuid.UUID(run_id))
    history_directories = {
        "pi": ("sessions",),
        "omp": ("sessions",),
        "codex": ("sessions", "archived_sessions"),
        "claude-code": ("projects",),
    }
    if provider not in history_directories or protocol not in ("acp", "tui"):
        raise ValueError("unsupported session history lane")
    parent = home
    for component in (".hsmii", "company-os", "runs", company_id, run_id, provider):
        parent /= component
        private_directory(parent)
    launch = Path(tempfile.mkdtemp(prefix="launch-", dir=parent))
    store = session_store(home, company_id, provider, workspace)
    for directory in history_directories[provider]:
        private_directory(store / directory)
        (launch / directory).symlink_to(store / directory, target_is_directory=True)
    with (launch / "launch.json").open("x", encoding="utf-8") as manifest:
        json.dump({
            "schema": "company_os.provider_session_history.v1",
            "company_id": company_id, "run_id": run_id, "provider": provider,
            "protocol": protocol, "workspace": workspace,
            "created_at": datetime.datetime.now(datetime.timezone.utc).isoformat(),
            "history": "session.jsonl" if provider == "pi" else history_directories[provider][0],
            "history_directories": list(history_directories[provider]),
            "session_store": str(store),
        }, manifest)
    (launch / "launch.json").chmod(0o600)
    return str(launch)


if __name__ == "__main__":
    os.umask(0o077)
    try:
        print(allocate(*sys.argv[1:]))
    except (ValueError, OSError, TypeError) as error:
        print(f"provider session history: {error}", file=sys.stderr)
        sys.exit(78)
