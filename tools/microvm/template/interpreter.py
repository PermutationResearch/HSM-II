"""Runs code for E2B's code-interpreter package, inside a sandbox, on port 49999.

Each context is a process of its own with an IPython shell, so that one that
hangs or dies leaves the others, and a restart is a new process.
"""

import base64
import io
import json
import os
import select
import signal
import socket
import subprocess
import sys
import threading
import uuid
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

MOST_CONTEXTS = 16
MOST_BODY = 4 * 1024 * 1024
GONE = {"type": "error", "name": "ContextDied", "value": "the context ended", "traceback": ""}
# What a result can be shown as, and the name E2B has for each.
FORMS = {
    "text/plain": "text",
    "text/html": "html",
    "text/markdown": "markdown",
    "image/svg+xml": "svg",
    "image/png": "png",
    "image/jpeg": "jpeg",
    "application/pdf": "pdf",
    "text/latex": "latex",
    "application/json": "json",
    "application/javascript": "javascript",
}


def work():
    """The process of one context: a line in is a cell, lines out are events."""
    from IPython.core.displayhook import DisplayHook
    from IPython.core.displaypub import DisplayPublisher
    from IPython.core.interactiveshell import InteractiveShell

    # The pipe to the server is kept apart; what anything else prints to the
    # first descriptor goes the way of errors.
    out = os.fdopen(os.dup(1), "w")
    os.dup2(2, 1)

    def emit(kind, **fields):
        out.write(json.dumps({"type": kind, **fields}) + "\n")
        out.flush()

    class Stream(io.TextIOBase):
        def __init__(self, kind):
            self.kind = kind

        def write(self, text):
            if text:
                now = datetime.now(timezone.utc).isoformat()
                emit(self.kind, text=text, timestamp=now)
            return len(text)

    def result(data, main):
        fields = {}
        for mime, value in data.items():
            if mime not in FORMS:
                continue
            if isinstance(value, bytes):
                value = base64.b64encode(value).decode()
            fields[FORMS[mime]] = value
        if fields:
            emit("result", is_main_result=main, **fields)

    class Shown(DisplayHook):
        def write_output_prompt(self):
            pass

        def write_format_data(self, format_dict, md_dict=None):
            result(format_dict, True)

    class Published(DisplayPublisher):
        def publish(self, data, *args, **kwargs):
            result(data, False)

    class Shell(InteractiveShell):
        displayhook_class = Shown
        display_pub_class = Published

        def _showtraceback(self, etype, evalue, stb):
            pass

    sys.stdout, sys.stderr = Stream("stdout"), Stream("stderr")
    shell = Shell.instance()
    # A program started in the background is told to ignore interrupts.
    signal.signal(signal.SIGINT, signal.default_int_handler)
    for line in sys.stdin:
        cell = json.loads(line)
        kept = dict(os.environ)
        os.environ.update(cell.get("env_vars") or {})
        try:
            ran = shell.run_cell(cell["code"], store_history=True)
            error = ran.error_before_exec or ran.error_in_exec
            if error is not None:
                import traceback

                trace = "".join(traceback.format_exception(error))
                emit("error", name=type(error).__name__, value=str(error), traceback=trace)
            figures(result)
        except KeyboardInterrupt:
            emit("error", name="KeyboardInterrupt", value="interrupted", traceback="")
        finally:
            os.environ.clear()
            os.environ.update(kept)
        emit("number_of_executions", execution_count=shell.execution_count - 1)
        emit("end_of_execution")


def figures(result):
    """Charts that a cell drew and did not show."""
    pyplot = sys.modules.get("matplotlib.pyplot")
    if pyplot is None:
        return
    for number in pyplot.get_fignums():
        picture = io.BytesIO()
        pyplot.figure(number).savefig(picture, format="png")
        result({"image/png": picture.getvalue()}, False)
    pyplot.close("all")


class Context:
    def __init__(self, cwd):
        self.id = str(uuid.uuid4())
        self.cwd = cwd
        self.busy = threading.Lock()
        self.start()

    def start(self):
        self.child = subprocess.Popen(
            [sys.executable, os.path.abspath(__file__), "--work"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            cwd=self.cwd,
            env={**os.environ, "MPLBACKEND": "Agg"},
            text=True,
        )

    def stop(self):
        self.child.kill()
        self.child.wait()

    def told(self):
        return {"id": self.id, "language": "python", "cwd": self.cwd}


contexts = {}
made = threading.Lock()


def new_context(cwd):
    with made:
        if len(contexts) >= MOST_CONTEXTS:
            return None
        context = Context(cwd or os.path.expanduser("~"))
        contexts[context.id] = context
        return context


def default_context():
    with made:
        if "default" not in contexts:
            contexts["default"] = Context(os.path.expanduser("~"))
            contexts["default"].id = "default"
        return contexts["default"]


class Server(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def reply(self, status, body=None):
        data = b"" if body is None else json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def asked(self):
        length = int(self.headers.get("Content-Length") or 0)
        if length > MOST_BODY:
            raise ValueError("the request is too long")
        return json.loads(self.rfile.read(length) or b"{}")

    def do_GET(self):
        if self.path == "/health":
            return self.reply(200, "OK")
        if self.path == "/contexts":
            return self.reply(200, [c.told() for c in contexts.values()])
        self.reply(404, {"message": "there is no such address"})

    def do_DELETE(self):
        context = contexts.pop(self.path.removeprefix("/contexts/"), None)
        if context is None:
            return self.reply(404, {"message": "there is no such context"})
        context.stop()
        self.reply(204)

    def do_POST(self):
        try:
            ask = self.asked()
        except ValueError as e:
            return self.reply(400, {"message": str(e)})
        if ask.get("language") not in (None, "python"):
            return self.reply(400, {"message": "only Python runs here"})
        if self.path == "/execute":
            return self.execute(ask)
        if self.path == "/contexts":
            context = new_context(ask.get("cwd"))
            if context is None:
                return self.reply(429, {"message": "there are too many contexts"})
            return self.reply(201, context.told())
        parts = self.path.split("/")
        if len(parts) == 4 and parts[1] == "contexts" and parts[3] == "restart":
            context = contexts.get(parts[2])
            if context is None:
                return self.reply(404, {"message": "there is no such context"})
            context.stop()
            context.start()
            return self.reply(204)
        self.reply(404, {"message": "there is no such address"})

    def execute(self, ask):
        wanted = ask.get("context_id")
        context = contexts.get(wanted) if wanted else default_context()
        if context is None:
            return self.reply(404, {"message": "there is no such context"})
        with context.busy:
            if context.child.poll() is not None:
                context.start()
            child = context.child
            cell = {"code": ask.get("code", ""), "env_vars": ask.get("env_vars")}
            child.stdin.write(json.dumps(cell) + "\n")
            child.stdin.flush()
            # No length: the answer ends with the connection.
            self.send_response(200)
            self.send_header("Content-Type", "application/x-ndjson")
            self.send_header("Connection", "close")
            self.end_headers()
            self.close_connection = True
            done = threading.Event()
            threading.Thread(target=self.watch, args=(child, done)).start()
            try:
                for line in child.stdout:
                    if json.loads(line)["type"] == "end_of_execution":
                        return
                    self.send(line)
                self.send(json.dumps(GONE) + "\n")
            finally:
                done.set()

    def send(self, line):
        try:
            self.wfile.write(line.encode())
            self.wfile.flush()
        except OSError:
            # The caller gave up; the watcher sees to the cell.
            pass

    def watch(self, child, done):
        """Interrupts the cell when the caller hangs up, also while it is silent."""
        while not done.wait(0.2):
            if not select.select([self.connection], [], [], 0)[0]:
                continue
            if not self.connection.recv(1, socket.MSG_PEEK):
                child.send_signal(signal.SIGINT)
                return


if __name__ == "__main__":
    if "--work" in sys.argv:
        work()
    else:
        ThreadingHTTPServer(("127.0.0.1", 49999), Server).serve_forever()
