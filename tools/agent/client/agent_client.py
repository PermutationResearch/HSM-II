"""Drives `agent chat --json` from a program. Python 3.9 or newer, nothing else.

    with Agent(dir="project", args=["--model", "m"]) as a:
        print(a.prompt("What does this do?").text)
"""

from __future__ import annotations

import base64
import collections
import json
import mimetypes
import os
import subprocess
import threading
from concurrent.futures import Future
from dataclasses import dataclass
from typing import Any, Callable, Optional


class AgentError(Exception):
    pass


@dataclass
class Answer:
    text: str
    ok: bool
    cost: float
    why: str = ""

    def require_assistant_text(self) -> str:
        """The answer's words, or an error if there are none."""
        if not self.ok or not self.text:
            raise AgentError(self.why or "there was no answer")
        return self.text


@dataclass
class Tool:
    description: str
    run: Callable[[Any], Any]
    #: A JSON schema of what it takes.
    input: Optional[dict] = None
    #: It only looks, so plan mode may use it too.
    looks: bool = False


def picture(path: str) -> dict:
    """A picture file, for `prompt(images=[...])`."""
    with open(path, "rb") as f:
        data = base64.b64encode(f.read()).decode()
    return {"type": mimetypes.guess_type(path)[0] or "", "data": data}


class Agent:
    """One chat. `question` gets a dict with `kind`, `text` and `choices`, and
    answers `y`, `n` or `a` to leave (`kind` is `allow`), else what is asked."""

    def __init__(
        self,
        dir: str = ".",
        program: str = "agent",
        args: Optional[list] = None,
        env: Optional[dict] = None,
        tools: Optional[dict] = None,
        question: Optional[Callable[[dict], str]] = None,
        on_event: Optional[Callable[[dict], None]] = None,
    ):
        #: The chat's name; `--resume` takes it up again.
        self.chat = ""
        self._question, self._on_event = question, on_event
        self._tools: dict = {}
        self._waiting: "collections.OrderedDict[str, tuple[Future, list]]" = (
            collections.OrderedDict()
        )
        self._lock = threading.Lock()
        self._pipe = threading.Lock()
        self._count = 0
        self._ended: Optional[AgentError] = None
        self._errors = ""
        self._begun: Future = Future()
        try:
            self._child = subprocess.Popen(
                [program, "chat", dir, "--json", *(args or [])],
                env={**os.environ, **(env or {})},
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                encoding="utf-8",
            )
        except OSError as e:
            raise AgentError(str(e)) from e
        self._err = threading.Thread(target=self._complain, daemon=True)
        self._err.start()
        self._ear = threading.Thread(target=self._listen, daemon=True)
        self._ear.start()
        self._begun.result()
        if tools:
            self.lend(tools)

    def prompt(self, text: str, images: Optional[list] = None) -> Answer:
        """Asks, and gives back the whole answer."""
        return self.ask(text, images).result()

    def ask(self, text: str, images: Optional[list] = None) -> "Future[Answer]":
        """Like `prompt`, without waiting."""
        return self._request({"say": text, **({"images": images} if images else {})})

    def steer(self, text: str) -> None:
        """Says something while it works, which it then takes into account."""
        self._send({"steer": text})

    def stop(self) -> None:
        self._send({"stop": True})

    def command(self, line: str) -> str:
        """One of the chat's commands, such as `/model NAME`; gives what it said."""
        return self._request({"do": line}).result()

    def run(self, command: str) -> dict:
        """Runs a command in the folder, with the chat's limits, unseen by the model."""
        return self._request({"run": command}).result()

    def get(self, what: str) -> Any:
        """state, talk, messages, models, chats, commands or tools."""
        return self._request({"get": what}).result()

    # omp's RpcClient names for what the above already does.

    def follow_up(self, text: str, images: Optional[list] = None) -> Answer:
        """Asked once what it is at is done."""
        return self.prompt(text, images)

    def abort(self) -> None:
        self.stop()

    def abort_and_prompt(self, text: str, images: Optional[list] = None) -> Answer:
        self.stop()
        return self.prompt(text, images)

    def get_state(self) -> dict:
        return self.get("state")

    def get_messages(self) -> list:
        return self.get("messages")

    def get_available_models(self) -> list:
        return self.get("models")

    def get_available_commands(self) -> list:
        return self.get("commands")

    def get_last_assistant_text(self) -> Optional[str]:
        said = [m for m in self.get("messages") if m.get("role") == "assistant"]
        return said[-1].get("content") if said else None

    def new_session(self) -> None:
        """Forgets what was said; the chat keeps its name."""
        self.command("/new")

    def compact(self, instructions: str = "") -> str:
        return self.command(f"/compact {instructions}".strip())

    def set_model(self, model: str) -> None:
        self.command(f"/model {model}")

    def set_thinking_level(self, level: str) -> None:
        self.command(f"/think {level}")

    def set_session_name(self, name: str) -> None:
        self.command(f"/name {name}")

    def switch_session(self, chat: str) -> None:
        """Goes on with another chat, by its number or name."""
        self.command(f"/resume {chat}")

    def fork(self) -> None:
        """Copies the chat and goes on in the copy."""
        self.command("/fork")

    def handoff(self, instructions: str = "") -> str:
        """A new chat that starts from a summary of this one."""
        return self.command(f"/handoff {instructions}".strip())

    def cycle_model(self) -> None:
        """The next model of `chat.cycle`."""
        self.command("/model next")

    def set_fast_mode(self, enabled: bool) -> None:
        self.command("/fast" if enabled else "/normal")

    def set_slow_mode(self, enabled: bool) -> None:
        self.command("/slow" if enabled else "/normal")

    def get_session_stats(self) -> str:
        """What this chat used."""
        return self.command("/usage")

    def bash(self, command: str) -> dict:
        return self.run(command)

    def export_html(self, path: str) -> None:
        """Writes the chat to a `.md` or `.html` file."""
        self.command(f"/export {path}")

    def lend(self, tools: dict) -> None:
        """Lends it tools that this program does, instead of those before."""
        self._lend(tools).result()
        self._tools = tools

    def close(self) -> int:
        """Ends the chat; it stays on disk. Gives back the exit code."""
        self._ended = self._ended or AgentError("the chat is closed")
        with self._pipe:
            try:
                self._child.stdin.close()
            except OSError:
                pass
        code = self._child.wait()
        if threading.current_thread() is not self._ear:
            self._ear.join()
        self._err.join()
        return code

    def __enter__(self) -> "Agent":
        return self

    def __exit__(self, *_: Any) -> None:
        self.close()

    def _lend(self, tools: dict) -> Future:
        rows = [
            {
                "name": n,
                "description": t.description,
                "looks": t.looks,
                **({"input": t.input} if t.input else {}),
            }
            for n, t in tools.items()
        ]
        return self._request({"tools": rows})

    def _send(self, line: dict) -> None:
        if self._ended:
            raise self._ended
        with self._pipe:
            try:
                self._child.stdin.write(json.dumps(line) + "\n")
                self._child.stdin.flush()
            except (OSError, ValueError) as e:
                raise self._ended or AgentError("the agent has ended") from e

    def _request(self, line: dict) -> Future:
        out: Future = Future()
        with self._lock:
            self._count += 1
            key = f"r{self._count}"
            self._waiting[key] = (out, [])
        try:
            self._send({"id": key, **line})
        except AgentError:
            with self._lock:
                self._waiting.pop(key, None)
            raise
        return out

    def _complain(self) -> None:
        for line in self._child.stderr:
            self._errors = (self._errors + line)[-4000:]

    def _listen(self) -> None:
        for line in self._child.stdout:
            self._hear(json.loads(line))
        self._child.wait()
        self._err.join(2)
        self._ended = self._ended or AgentError(
            self._errors.strip() or "the agent has ended"
        )
        with self._lock:
            left = [f for f, _ in self._waiting.values()]
            self._waiting.clear()
        for f in [self._begun, *left]:
            if not f.done():
                f.set_exception(self._ended)

    def _hear(self, e: dict) -> None:
        if self._on_event:
            self._on_event(e)
        kind = e["type"]
        if kind == "chat":
            self.chat = e["text"]
            if not self._begun.done():
                self._begun.set_result(None)
            elif self._tools:
                # Another chat does not know them yet.
                self._lend(self._tools)
        elif kind == "note":
            # Requests are answered in order, so it belongs to the first of them.
            with self._lock:
                for _, notes in self._waiting.values():
                    notes.append(e["text"])
                    break
        elif kind in ("question", "call"):
            work = self._answer if kind == "question" else self._call
            threading.Thread(target=work, args=(e,), daemon=True).start()
        elif kind in ("done", "reply"):
            with self._lock:
                found = self._waiting.pop(e.get("id"), None)
            if not found:
                return
            out, notes = found
            if kind == "done":
                out.set_result(Answer(e["text"], e["ok"], e["cost"], e.get("why", "")))
            elif e["ok"]:
                data = e.get("data")
                out.set_result("\n".join(notes) if data is None else data)
            else:
                out.set_exception(AgentError(e["text"]))

    def _answer(self, e: dict) -> None:
        # Without anybody to ask, leave is not given.
        said = "n" if e["kind"] == "allow" else ""
        try:
            if self._question:
                said = self._question(e)
        finally:
            self._tell({"id": e["id"], "answer": said})

    def _call(self, e: dict) -> None:
        try:
            got = self._tools[e["text"]].run(e["input"])
            said = {"answer": got if isinstance(got, str) else json.dumps(got)}
        except Exception as x:
            said = {"answer": "", "error": str(x) or type(x).__name__}
        self._tell({"id": e["id"], **said})

    def _tell(self, line: dict) -> None:
        try:
            self._send(line)
        except AgentError:
            pass


class RpcClient(Agent):
    """omp's `omp_rpc.RpcClient`: an `Agent` started by its provider and model."""

    def __init__(
        self,
        provider: Optional[str] = None,
        model: Optional[str] = None,
        cwd: str = ".",
        args: Optional[list] = None,
        **more: Any,
    ):
        named = f"{provider}/{model}" if provider and model else model
        super().__init__(cwd, args=[*(["--model", named] if named else []), *(args or [])], **more)

    prompt_and_wait = Agent.prompt
