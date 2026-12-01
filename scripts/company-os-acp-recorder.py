#!/usr/bin/env python3
"""Record a governed ACP chat in Company OS and rebuild it when its transcript is gone.

The provider broker runs this between the desktop (ACP client, our stdin and
stdout) and the provider adapter (Claude Code, Codex, OMP, PI; our child).
Frames are newline-delimited JSON-RPC and pass through unchanged except:

* ``session/prompt``: the user's text is recorded in Company OS as a user
  turn. When the turn ends (the prompt response arrives) the agent's
  ``agent_message_chunk`` text is recorded as the assistant reply.
* ``session/load`` that the provider refuses (its own transcript is missing:
  new machine, another provider, deleted store): the conversation is read back
  from Company OS, a fresh provider session is created with ``session/new``,
  the stored turns are replayed to the desktop as ``session/update`` history,
  and the first prompt in the new session carries that history. The desktop
  keeps using its original session id; the relay maps it to the new one.

Company OS is reached with the run capability grant the broker already
exported for the governance hook (``HSM_COMPANY_OS_RUN_GRANT*``). Recording
never blocks or alters the chat: a failed write is logged to stderr.
"""

from __future__ import annotations

import base64
import json
import os
import queue
import signal
import subprocess
import sys
import threading
import uuid
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple
from urllib import error, request

SCHEMA = "hsm.company_os.provider_conversation.v1"
GRANT_FILE_SCHEMA = "hsm.company_os.run_grant_file.v1"
GRANT_HEADER = "X-HSM-Run-Capability-Grant"
SIGNATURE_HEADER = "X-HSM-Run-Capability-Signature"
INTERNAL_ID_PREFIX = "company-os-recorder:"
MAX_TEXT_BYTES = 60_000
MAX_RESTORE_CHARS = 24_000
HTTP_TIMEOUT_SECONDS = 10.0


def log(message: str) -> None:
    sys.stderr.write(f"company-os-acp-recorder: {message}\n")
    sys.stderr.flush()


class CompanyOs:
    """Run-grant client for the provider-conversation endpoint."""

    def __init__(self, env: Dict[str, str]) -> None:
        self.base = env.get("HSM_CONSOLE_URL", "http://127.0.0.1:3847").rstrip("/")
        self.payload = env.get("HSM_COMPANY_OS_RUN_GRANT", "").strip()
        self.signature = env.get("HSM_COMPANY_OS_RUN_GRANT_SIGNATURE", "").strip()
        self.grant_file = env.get("HSM_COMPANY_OS_RUN_GRANT_FILE", "").strip()
        self.company_id = env.get("HSM_COMPANY_ID", "").strip()
        self.run_id = env.get("HSM_COMPANY_OS_RUN_ID", "").strip()
        if self.payload and not (self.company_id and self.run_id):
            claims = decode_grant(self.payload)
            self.company_id = self.company_id or str(claims.get("company_id", ""))
            self.run_id = self.run_id or str(claims.get("run_id", ""))

    @property
    def enabled(self) -> bool:
        return bool(self.payload and self.signature and self.company_id and self.run_id)

    def _grant(self) -> Tuple[str, str]:
        # The broker renews the grant in place; prefer the renewed copy.
        if self.grant_file:
            try:
                grant = json.loads(Path(self.grant_file).read_text(encoding="utf-8"))
                if (
                    isinstance(grant, dict)
                    and grant.get("schema") == GRANT_FILE_SCHEMA
                    and grant.get("company_id") == self.company_id
                    and grant.get("run_id") == self.run_id
                    and isinstance(grant.get("payload"), str)
                    and isinstance(grant.get("signature"), str)
                ):
                    return grant["payload"], grant["signature"]
            except (OSError, ValueError):
                pass
        return self.payload, self.signature

    def call(self, body: Dict[str, Any]) -> Dict[str, Any]:
        payload, signature = self._grant()
        url = (
            f"{self.base}/api/company/companies/{self.company_id}"
            f"/agent-runs/{self.run_id}/capability-actions/conversation"
        )
        req = request.Request(
            url,
            data=json.dumps({"schema": SCHEMA, **body}, separators=(",", ":")).encode("utf-8"),
            headers={
                "Content-Type": "application/json",
                "Accept": "application/json",
                GRANT_HEADER: payload,
                SIGNATURE_HEADER: signature,
            },
            method="POST",
        )
        with request.urlopen(req, timeout=HTTP_TIMEOUT_SECONDS) as response:
            parsed = json.loads(response.read(4 * 1024 * 1024))
        if not isinstance(parsed, dict):
            raise ValueError("Company OS returned a non-object")
        return parsed


def decode_grant(payload: str) -> Dict[str, Any]:
    try:
        raw = base64.urlsafe_b64decode(payload + ("=" * (-len(payload) % 4)))
        claims = json.loads(raw)
    except (ValueError, UnicodeDecodeError):
        return {}
    return claims if isinstance(claims, dict) else {}


def prompt_text(prompt: Any) -> str:
    if not isinstance(prompt, list):
        return ""
    parts = [
        block.get("text", "")
        for block in prompt
        if isinstance(block, dict) and block.get("type") == "text" and isinstance(block.get("text"), str)
    ]
    return "\n".join(part for part in parts if part)


def clamp(text: str) -> str:
    data = text.encode("utf-8")
    if len(data) <= MAX_TEXT_BYTES:
        return text
    return data[: MAX_TEXT_BYTES - 3].decode("utf-8", "ignore") + "..."


def render_restore(history: Dict[str, Any]) -> str:
    lines: List[str] = []
    summary = history.get("summary_context")
    if isinstance(summary, str) and summary.strip():
        lines.append(summary.strip())
    for message in history.get("messages") or []:
        if not isinstance(message, dict):
            continue
        speaker = "User" if message.get("role") == "user" else "Assistant"
        lines.append(f"{speaker}: {message.get('text', '')}")
    body = "\n\n".join(lines)
    if len(body) > MAX_RESTORE_CHARS:
        body = "..." + body[-MAX_RESTORE_CHARS:]
    return (
        "Earlier in this conversation (restored from Company OS because the provider's "
        "own session history was unavailable):\n\n" + body
    )


class Recorder:
    def __init__(self, company_os: CompanyOs, to_client, to_agent) -> None:
        self.company_os = company_os
        self.to_client = to_client
        self.to_agent = to_agent
        self.lock = threading.Lock()
        self.pending: Dict[Any, Tuple[str, Dict[str, Any]]] = {}
        self.alias: Dict[str, str] = {}  # desktop session id -> provider session id
        self.reverse: Dict[str, str] = {}  # provider session id -> desktop session id
        self.turns: Dict[str, str] = {}  # desktop session id -> open turn id
        self.agent_text: Dict[str, List[str]] = {}  # desktop session id -> reply chunks
        self.restore: Dict[str, str] = {}  # desktop session id -> history for next prompt
        self.rebuilds: Dict[str, Dict[str, Any]] = {}  # internal request id -> rebuild state
        self.next_internal = 0
        self.writes: "queue.Queue[Optional[Dict[str, Any]]]" = queue.Queue()
        self.writer = threading.Thread(target=self._write_loop, daemon=True)
        if company_os.enabled:
            self.writer.start()

    # -- Company OS writes (ordered, off the frame path) --------------------

    def _write_loop(self) -> None:
        while True:
            body = self.writes.get()
            if body is None:
                return
            for attempt in (1, 2):
                try:
                    self.company_os.call(body)
                    break
                except (error.URLError, OSError, ValueError) as exc:
                    if attempt == 2:
                        log(f"could not record {body.get('role')} turn in Company OS: {exc}")

    def _record(self, session_id: str, turn_id: str, role: str, text: str) -> None:
        if not self.company_os.enabled or not text.strip():
            return
        self.writes.put(
            {
                "operation": "append",
                "session_id": session_id,
                "turn_id": turn_id,
                "role": role,
                "text": clamp(text),
                "idempotency_key": f"{session_id}:{turn_id}:{role}",
            }
        )

    def close(self, timeout: float = 10.0) -> None:
        if self.company_os.enabled:
            self.writes.put(None)
            self.writer.join(timeout)

    # -- desktop -> provider ---------------------------------------------------

    def from_client(self, message: Dict[str, Any]) -> Dict[str, Any]:
        method = message.get("method")
        params = message.get("params") if isinstance(message.get("params"), dict) else None
        with self.lock:
            desktop_sid = params.get("sessionId") if params else None
            if method in ("session/new", "session/load", "session/prompt") and "id" in message:
                self.pending[message["id"]] = (method, dict(params or {}))
            if method == "session/prompt" and isinstance(desktop_sid, str):
                turn_id = str(uuid.uuid4())
                self.turns[desktop_sid] = turn_id
                self.agent_text[desktop_sid] = []
                self._record(desktop_sid, turn_id, "user", prompt_text(params.get("prompt")))
                restored = self.restore.pop(desktop_sid, None)
                if restored is not None:
                    params = dict(params)
                    params["prompt"] = [{"type": "text", "text": restored}] + list(params.get("prompt") or [])
                    message = {**message, "params": params}
            if params is not None and isinstance(desktop_sid, str) and desktop_sid in self.alias:
                message = {**message, "params": {**message["params"], "sessionId": self.alias[desktop_sid]}}
        return message

    # -- provider -> desktop -----------------------------------------------------

    def from_agent(self, message: Dict[str, Any]) -> Optional[Dict[str, Any]]:
        """Return the frame to forward to the desktop, or None to swallow it."""
        message_id = message.get("id")
        if isinstance(message_id, str) and message_id.startswith(INTERNAL_ID_PREFIX):
            self._finish_rebuild(message_id, message)
            return None
        params = message.get("params") if isinstance(message.get("params"), dict) else None
        with self.lock:
            if params is not None:
                provider_sid = params.get("sessionId")
                desktop_sid = self.reverse.get(provider_sid, provider_sid) if isinstance(provider_sid, str) else None
                if message.get("method") == "session/update" and isinstance(desktop_sid, str):
                    update = params.get("update") if isinstance(params.get("update"), dict) else {}
                    content = update.get("content") if isinstance(update.get("content"), dict) else {}
                    if (
                        update.get("sessionUpdate") == "agent_message_chunk"
                        and content.get("type") == "text"
                        and desktop_sid in self.turns
                    ):
                        self.agent_text.setdefault(desktop_sid, []).append(str(content.get("text", "")))
                if isinstance(provider_sid, str) and provider_sid in self.reverse:
                    message = {**message, "params": {**params, "sessionId": self.reverse[provider_sid]}}
            if message_id is None or message_id not in self.pending or "method" in message:
                return message
            method, request_params = self.pending.pop(message_id)
            desktop_sid = request_params.get("sessionId")
            if method == "session/prompt" and isinstance(desktop_sid, str):
                turn_id = self.turns.pop(desktop_sid, None)
                reply = "".join(self.agent_text.pop(desktop_sid, []))
                if turn_id is not None:
                    self._record(desktop_sid, turn_id, "assistant", reply)
                return message
            if method == "session/load" and "error" in message and isinstance(desktop_sid, str):
                if self._start_rebuild(message, request_params, desktop_sid):
                    return None
            return message

    def _start_rebuild(self, load_error: Dict[str, Any], load_params: Dict[str, Any], desktop_sid: str) -> bool:
        if not self.company_os.enabled:
            return False
        try:
            history = self.company_os.call({"operation": "load", "session_id": desktop_sid})
        except (error.URLError, OSError, ValueError) as exc:
            log(f"could not read conversation {desktop_sid} from Company OS: {exc}")
            return False
        if not history.get("found") or not (history.get("messages") or history.get("summary_context")):
            return False
        self.next_internal += 1
        internal_id = f"{INTERNAL_ID_PREFIX}{self.next_internal}"
        self.rebuilds[internal_id] = {
            "load_error": load_error,
            "desktop_sid": desktop_sid,
            "history": history,
        }
        new_params: Dict[str, Any] = {
            "cwd": load_params.get("cwd"),
            "mcpServers": load_params.get("mcpServers") or [],
        }
        self.to_agent({"jsonrpc": "2.0", "id": internal_id, "method": "session/new", "params": new_params})
        return True

    def _finish_rebuild(self, internal_id: str, response: Dict[str, Any]) -> None:
        with self.lock:
            state = self.rebuilds.pop(internal_id, None)
            if state is None:
                return
            load_error = state["load_error"]
            desktop_sid = state["desktop_sid"]
            result = response.get("result") if isinstance(response.get("result"), dict) else None
            new_sid = result.get("sessionId") if result else None
            if not isinstance(new_sid, str) or not new_sid:
                self.to_client(load_error)
                return
            self.alias[desktop_sid] = new_sid
            self.reverse[new_sid] = desktop_sid
            history = state["history"]
            self.restore[desktop_sid] = render_restore(history)
        for message in history.get("messages") or []:
            if not isinstance(message, dict):
                continue
            kind = "user_message_chunk" if message.get("role") == "user" else "agent_message_chunk"
            self.to_client(
                {
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": {
                        "sessionId": desktop_sid,
                        "update": {"sessionUpdate": kind, "content": {"type": "text", "text": str(message.get("text", ""))}},
                    },
                }
            )
        loaded = {key: value for key, value in result.items() if key != "sessionId"}
        self.to_client({"jsonrpc": "2.0", "id": load_error.get("id"), "result": loaded})
        log(f"rebuilt session {desktop_sid} from Company OS as provider session {new_sid}")


def main(argv: List[str]) -> int:
    if "--" not in argv or argv.index("--") == len(argv) - 1:
        log("usage: company-os-acp-recorder.py -- <adapter> [args...]")
        return 64
    command = argv[argv.index("--") + 1 :]
    child = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0)

    def forward_signal(signum, _frame) -> None:
        if child.poll() is None:
            child.send_signal(signum)

    for signum in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(signum, forward_signal)

    out_lock = threading.Lock()
    in_lock = threading.Lock()

    def write_line(stream, lock, data: bytes) -> None:
        with lock:
            try:
                stream.write(data)
                stream.flush()
            except (BrokenPipeError, OSError, ValueError):
                pass

    def to_client(message: Dict[str, Any]) -> None:
        write_line(sys.stdout.buffer, out_lock, json.dumps(message, separators=(",", ":")).encode("utf-8") + b"\n")

    def to_agent(message: Dict[str, Any]) -> None:
        write_line(child.stdin, in_lock, json.dumps(message, separators=(",", ":")).encode("utf-8") + b"\n")

    recorder = Recorder(CompanyOs(dict(os.environ)), to_client, to_agent)

    def relay(source, handle, sink, lock) -> None:
        for raw in iter(source.readline, b""):
            try:
                message = json.loads(raw)
            except (UnicodeDecodeError, ValueError):
                write_line(sink, lock, raw)
                continue
            if not isinstance(message, dict):
                write_line(sink, lock, raw)
                continue
            try:
                forwarded = handle(message)
            except Exception as exc:  # recording must never break the chat
                log(f"passing frame through unrecorded: {exc}")
                forwarded = message
            if forwarded is message:
                write_line(sink, lock, raw if raw.endswith(b"\n") else raw + b"\n")
            elif forwarded is not None:
                write_line(sink, lock, json.dumps(forwarded, separators=(",", ":")).encode("utf-8") + b"\n")

    def client_side() -> None:
        relay(sys.stdin.buffer, recorder.from_client, child.stdin, in_lock)
        with in_lock:
            try:
                child.stdin.close()
            except OSError:
                pass

    threading.Thread(target=client_side, daemon=True).start()
    relay(child.stdout, recorder.from_agent, sys.stdout.buffer, out_lock)
    status = child.wait()
    recorder.close()
    return status


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
