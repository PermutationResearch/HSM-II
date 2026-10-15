"""Dev-session file leases for interactive Claude Code / Codex sessions.

Bead hsm-flywheel-guide-adoption-ydfh.4; design and decisions in
docs/company-os/DEV_SESSION_FILE_LEASES.md. Phase 1:

- After a successful structured file edit (PostToolUse), ask Company OS to
  renew-or-acquire an exclusive lease on each edited path for this session.
  PostToolUse, because its `additionalContext` is what reaches the model in
  both harnesses; a warn-only phase loses nothing by learning after the edit.
- A conflict never blocks: it returns a warning naming the session that holds
  the file, for the hook to show the model.
- Fail open. No binding, Company OS down, slow, or erroring: the edit proceeds.
  After a failure, calls are skipped for BACKOFF_SECONDS so a down service
  does not add a timeout to every edit, and only the first failure warns.
- On session end, release every lease the session holds.

The binding is read from the checkout's `.env.br-bv.local` file (the same
binding the Beads projection uses), never from the environment: setting
HSM_COMPANY_ID / HSM_PRINCIPAL_TOKEN in the environment switches the
governance hook into fail-closed enforce mode.

Lease paths are `checkouts/<key>/<repo-relative path>`, where `key` is the
first 12 hex digits of sha256(checkout toplevel), so the same file in two
worktrees is not a shared-tree conflict.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import tempfile
import time
from pathlib import Path
from typing import Any, Callable
from urllib import error, request

LEASE_TOOLS = {"write", "edit", "multiedit", "notebookedit", "apply_patch"}
HARNESSES = {"claude", "codex"}
TTL_SECONDS = 15 * 60
DEFAULT_TIMEOUT_SECONDS = 0.3
BACKOFF_SECONDS = 60
MAX_PATHS = 32
BINDING_FILE = ".env.br-bv.local"

Transport = Callable[[str, dict[str, Any], str, float], dict[str, Any]]


class LeaseUnavailable(RuntimeError):
    pass


def checkout_root(cwd: str) -> Path | None:
    """Nearest ancestor holding `.git` (a directory, or a linked worktree's
    file). Pure filesystem walk: this runs on every edit, so no subprocess."""
    current = Path(cwd).resolve(strict=False)
    for candidate in (current, *current.parents):
        if (candidate / ".git").exists():
            return candidate
    return None


def main_checkout(root: Path) -> Path | None:
    """For a linked worktree, the main checkout (from `.git` -> gitdir ->
    commondir). None when `root` is itself a main checkout or unreadable."""
    dot_git = root / ".git"
    if not dot_git.is_file():
        return None
    try:
        line = dot_git.read_text(encoding="utf-8").strip()
        if not line.startswith("gitdir:"):
            return None
        gitdir = Path(line.split(":", 1)[1].strip())
        gitdir = gitdir if gitdir.is_absolute() else (root / gitdir)
        common_rel = (gitdir / "commondir").read_text(encoding="utf-8").strip()
        common = Path(common_rel) if Path(common_rel).is_absolute() else gitdir / common_rel
        return common.resolve(strict=False).parent
    except OSError:
        return None


def checkout_key(root: Path) -> str:
    return hashlib.sha256(str(root).encode("utf-8")).hexdigest()[:12]


def _parse_binding(path: Path) -> dict[str, str]:
    values: dict[str, str] = {}
    try:
        text = path.read_text(encoding="utf-8")
    except OSError:
        return values
    for line in text.splitlines():
        line = line.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        key, value = line.split("=", 1)
        values[key.strip()] = value.strip().strip("'\"")
    return values


def read_binding(root: Path) -> dict[str, str] | None:
    """Company binding for this checkout, or None when there is none.

    Order: HSM_DEV_LEASE_BINDING_FILE, the checkout's own binding file, then
    the main checkout's (a linked worktree has no copy of the ignored file).
    """
    candidates: list[Path] = []
    explicit = os.environ.get("HSM_DEV_LEASE_BINDING_FILE", "").strip()
    if explicit:
        candidates.append(Path(explicit))
    candidates.append(root / BINDING_FILE)
    main = main_checkout(root)
    if main is not None:
        candidates.append(main / BINDING_FILE)
    for candidate in candidates:
        values = _parse_binding(candidate)
        company_id = values.get("HSM_COMPANY_ID", "")
        token = values.get("HSM_PRINCIPAL_TOKEN", "")
        if company_id and token:
            return {"company_id": company_id, "principal_token": token}
    return None


PATCH_FILE_RE = re.compile(r"^\*\*\* (?:(?:Add|Update|Delete) File|Move to): (.+?)\s*$", re.MULTILINE)


def edit_targets(tool_name: str, tool_input: dict[str, Any], cwd: str) -> list[str]:
    """Absolute paths a structured edit touched.

    Claude: `file_path` (Write/Edit/MultiEdit) or `notebook_path`
    (NotebookEdit). Codex `apply_patch` (rust-v0.160.0): the patch text is in
    `tool_input.command`; `patch` / `patch_text` / `input` are accepted too.
    Rename destinations (`*** Move to:`) count as edited.
    """
    raw: list[str] = []
    for key in ("file_path", "notebook_path", "path"):
        value = tool_input.get(key)
        if isinstance(value, str) and value.strip():
            raw.append(value.strip())
    if tool_name.lower() == "apply_patch":
        for key in ("command", "patch", "patch_text", "input"):
            value = tool_input.get(key)
            if isinstance(value, str):
                raw.extend(match.group(1) for match in PATCH_FILE_RE.finditer(value))
    out: list[str] = []
    for value in raw:
        path = Path(value).expanduser()
        absolute = str((path if path.is_absolute() else Path(cwd) / path).resolve(strict=False))
        if absolute not in out:
            out.append(absolute)
    return out


def lease_paths(targets: list[str], root: Path) -> list[str]:
    """Absolute edit targets -> `checkouts/<key>/<rel>` lease paths.

    Targets outside the checkout and directories are dropped; the rest are
    capped at MAX_PATHS.
    """
    key = checkout_key(root)
    out: list[str] = []
    for target in targets:
        path = Path(target)
        try:
            rel = path.resolve(strict=False).relative_to(root)
        except ValueError:
            continue
        if not rel.parts or path.is_dir():
            continue
        lease = f"checkouts/{key}/{rel.as_posix()}"
        if lease not in out:
            out.append(lease)
    return out[:MAX_PATHS]


def _session_id(data: dict[str, Any]) -> str | None:
    value = data.get("session_id")
    if isinstance(value, str) and 0 < len(value) <= 128:
        return value
    return None


def _backoff_marker(session_id: str) -> Path:
    digest = hashlib.sha256(session_id.encode("utf-8")).hexdigest()[:16]
    return Path(tempfile.gettempdir()) / "hsm-dev-session-leases" / f"{digest}.unavailable"


def _in_backoff(marker: Path) -> bool:
    try:
        return time.time() - marker.stat().st_mtime < BACKOFF_SECONDS
    except OSError:
        return False


def _mark_unavailable(marker: Path) -> bool:
    """Record a failure. True when this is the first failure (warn once)."""
    first = not marker.exists()
    try:
        marker.parent.mkdir(parents=True, exist_ok=True)
        marker.touch()
    except OSError:
        pass
    return first


def http_transport(url: str, payload: dict[str, Any], principal_token: str, timeout: float) -> dict[str, Any]:
    headers = {
        "Content-Type": "application/json",
        "Accept": "application/json",
        "X-HSM-Principal-Token": principal_token,
        "X-HSM-Principal-Company-Id": str(payload.get("company_id", "")),
    }
    transport = (
        os.environ.get("HSM_COMPANY_API_BEARER_TOKEN") or os.environ.get("HSM_COMPANY_API_TOKEN") or ""
    ).strip()
    if transport:
        headers["Authorization"] = f"Bearer {transport}"
    body = {key: value for key, value in payload.items() if key != "company_id"}
    req = request.Request(
        url, data=json.dumps(body, separators=(",", ":")).encode("utf-8"), headers=headers, method="POST"
    )
    try:
        with request.urlopen(req, timeout=timeout) as response:
            raw = response.read(1_048_577)
    except error.HTTPError as exc:
        raise LeaseUnavailable(f"HTTP {exc.code}") from exc
    except (error.URLError, TimeoutError, OSError) as exc:
        raise LeaseUnavailable(str(exc)) from exc
    try:
        parsed = json.loads(raw)
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise LeaseUnavailable("invalid JSON") from exc
    if not isinstance(parsed, dict):
        raise LeaseUnavailable("response is not an object")
    return parsed


def _url(company_id: str, action: str) -> str:
    base = os.environ.get("HSM_CONSOLE_URL", "http://127.0.0.1:3847").rstrip("/")
    return f"{base}/api/company/companies/{company_id}/workspace/file-leases/{action}"


def _timeout() -> float:
    raw = os.environ.get("HSM_DEV_LEASE_TIMEOUT_SECONDS", "")
    try:
        value = float(raw) if raw else DEFAULT_TIMEOUT_SECONDS
    except ValueError:
        value = DEFAULT_TIMEOUT_SECONDS
    return min(max(value, 0.05), 5.0)


def _age(expires_at: Any) -> str:
    return f"lease expires {expires_at}" if isinstance(expires_at, str) else "lease active"


def conflict_warning(results: list[dict[str, Any]], root: Path) -> str | None:
    prefix = f"checkouts/{checkout_key(root)}/"
    lines = []
    for result in results:
        if result.get("outcome") != "conflict":
            continue
        path = str(result.get("path", ""))
        shown = path[len(prefix):] if path.startswith(prefix) else path
        holder = str(result.get("holder_agent_id", "another session"))
        session = holder.split("/dev:", 1)[-1] if "/dev:" in holder else holder
        lines.append(f"- {shown}: being edited by {session} ({_age(result.get('holder_expires_at'))})")
    if not lines:
        return None
    return (
        "Shared tree: another live agent session holds a lease on files you are editing. "
        "Coordinate before overwriting its work (AGENTS.md, Shared Working Tree):\n" + "\n".join(lines)
    )


def after_edit(data: dict[str, Any], harness: str, transport: Transport = http_transport) -> str | None:
    """Ensure leases for a completed edit (PostToolUse).

    Returns a warning for the model, or None. Never raises: every failure path
    returns None or a one-time unavailability notice.
    """
    try:
        tool_name = str(data.get("tool_name", ""))
        tool_input = data.get("tool_input")
        session_id = _session_id(data)
        if (
            harness not in HARNESSES
            or tool_name.lower() not in LEASE_TOOLS
            or not session_id
            or not isinstance(tool_input, dict)
            or data.get("is_error")
            or data.get("tool_error") is not None
        ):
            return None
        cwd = str(data.get("cwd") or os.getcwd())
        root = checkout_root(cwd)
        if root is None:
            return None
        paths = lease_paths(edit_targets(tool_name, tool_input, cwd), root)
        if not paths:
            return None
        binding = read_binding(root)
        if binding is None:
            return None
        marker = _backoff_marker(session_id)
        if _in_backoff(marker):
            return None
        payload = {
            "company_id": binding["company_id"],
            "harness": harness,
            "session_id": session_id,
            "paths": paths,
            "ttl_seconds": TTL_SECONDS,
        }
        try:
            response = transport(_url(binding["company_id"], "ensure"), payload, binding["principal_token"], _timeout())
        except LeaseUnavailable as exc:
            if _mark_unavailable(marker):
                return f"Shared-tree file leases are unavailable ({exc}); edits proceed without them."
            return None
        try:
            marker.unlink()
        except OSError:
            pass
        results = response.get("results")
        return conflict_warning(results, root) if isinstance(results, list) else None
    except Exception:  # noqa: BLE001 - fail open by contract
        return None


def post_tool_output(warning: str) -> str:
    """PostToolUse stdout that reaches the model in Claude Code and Codex.

    Tool-hook plain stdout is ignored by both; `additionalContext` under
    `hookSpecificOutput` is injected (Claude: code.claude.com/docs/en/hooks.md;
    Codex rust-v0.160.0: hooks/src/events/post_tool_use.rs).
    """
    return json.dumps(
        {"hookSpecificOutput": {"hookEventName": "PostToolUse", "additionalContext": warning}},
        separators=(",", ":"),
    )


def session_end(data: dict[str, Any], harness: str, transport: Transport = http_transport) -> None:
    """Release the session's leases. Never raises; expiry is the fallback."""
    try:
        session_id = _session_id(data)
        if harness not in HARNESSES or not session_id:
            return
        root = checkout_root(str(data.get("cwd") or os.getcwd()))
        binding = read_binding(root) if root else None
        if binding is None:
            return
        transport(
            _url(binding["company_id"], "release-session"),
            {"company_id": binding["company_id"], "harness": harness, "session_id": session_id},
            binding["principal_token"],
            _timeout(),
        )
    except Exception:  # noqa: BLE001 - fail open by contract
        return
