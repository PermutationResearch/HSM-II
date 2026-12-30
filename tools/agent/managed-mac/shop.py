"""Per-session command transport for the guarded macOS launcher."""
import array
import json
import os
from pathlib import Path
import socket
import struct
import sys

BASE = Path(__file__).resolve().parent
MAX = 1024 * 1024
ENV = ("PATH", "USER", "LOGNAME", "LANG", "LC_ALL", "TERM", "PS1", "NO_COLOR",
       "GIT_TERMINAL_PROMPT", "GIT_PAGER", "PAGER", "AGENT_INSIDE")


def client(session, root, scratch, mode, closed, *command):
    folder = Path(session)
    if folder.parent != BASE / "run" or not folder.name.startswith("session-"):
        raise ValueError("missing managed session")
    env = {k: os.environ[k] for k in ENV if k in os.environ}
    body = json.dumps([root, scratch, mode, json.loads(closed), command, env]).encode()
    if not 0 < len(body) <= MAX:
        raise ValueError("oversized command")
    os.chdir(folder)
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as link:
        link.connect("shop")
        fds = array.array("i", [0, 1, 2])
        link.sendmsg([b"S"], [(socket.SOL_SOCKET, socket.SCM_RIGHTS, fds)])
        link.sendall(struct.pack("!I", len(body)) + body)
        return exact(link, 1)[0]


def exact(link, size):
    data = link.recv(size, socket.MSG_WAITALL)
    if len(data) != size:
        raise ValueError("incomplete command exchange")
    return data


def authorized(link, parent):
    # Darwin LOCAL_PEERPID, then PROC_PIDT_SHORTBSDINFO. Accept only the
    # launcher process tree, including an agent MCP server started by Codex.
    import ctypes
    lib = ctypes.CDLL("/usr/lib/libproc.dylib")
    pid = link.getsockopt(0, 2)
    sandbox = ctypes.CDLL("/usr/lib/libsandbox.1.dylib").sandbox_check
    sandbox.argtypes = [ctypes.c_int, ctypes.c_char_p, ctypes.c_int]
    marker = ctypes.c_char_p(os.fsencode(BASE / "policy-marker"))
    if sandbox(pid, b"file-read-data", 1, marker) != 1:
        return False
    while pid > 1:
        if pid == parent:
            return os.getppid() == parent
        info = (ctypes.c_uint32 * 16)()
        if lib.proc_pidinfo(pid, 13, 0, info, ctypes.sizeof(info)) < 8:
            return False
        pid = info[1]
    return False


def confined(fixed, request, fds):
    import subprocess
    root, scratch, mode, closed, words, env = request
    if mode not in ("read", "write") or not words or words[0].startswith("-"):
        raise ValueError("invalid command")
    if not isinstance(closed, list) or not isinstance(words, list):
        raise ValueError("invalid shop")
    for path in (root, scratch):
        if not os.path.isabs(path) or os.path.realpath(path) == "/" or not os.path.isdir(path):
            raise ValueError("invalid workspace")
    home = str(Path.home())
    profile = fixed
    if mode == "read":
        profile += '(deny file-write* (subpath (param "ROOT")))\n'
    params = {"ROOT": root, "SCRATCH": scratch, "HOME": home}
    for index, path in enumerate([*closed, str(BASE)]):
        key = f"CLOSED{index}"
        params[key] = path
        profile += f'(deny file-read* file-write* (subpath (param "{key}")))\n'
    # The normal file rules hide .env contents but still allow truncation.
    profile += r'(deny file-write* (regex #"/\.env(\.[^/]*)?$"))'
    # The shell never needs the relay. Deny local sockets and DNS too.
    profile += '(deny network*)(deny mach-lookup (global-name "com.apple.mDNSResponder"))'
    args = ["/usr/bin/sandbox-exec", "-p", profile]
    for key, value in params.items():
        args.extend(["-D", f"{key}={value}"])
    clean = {k: env[k] for k in ENV if k in env}
    clean.update(HOME=home, TMPDIR=scratch, SHELL="/bin/bash")
    return subprocess.Popen(args + words, cwd=root, env=clean, start_new_session=True,
                            stdin=fds[0], stdout=fds[1], stderr=fds[2], close_fds=True)


def run(link, parent, fixed):
    import select
    import signal
    with link:
        link.settimeout(5)
        if not authorized(link, parent):
            return
        fds = array.array("i")
        try:
            tag, ancillary, flags, _ = link.recvmsg(1, socket.CMSG_SPACE(3 * fds.itemsize))
            for level, kind, data in ancillary:
                if level == socket.SOL_SOCKET and kind == socket.SCM_RIGHTS:
                    fds.frombytes(data)
            if tag != b"S" or len(fds) != 3 or flags & socket.MSG_CTRUNC:
                raise ValueError("invalid descriptors")
            size, = struct.unpack("!I", exact(link, 4))
            if not 0 < size <= MAX:
                raise ValueError("invalid request size")
            proc = confined(fixed, json.loads(exact(link, size)), fds)
        finally:
            for fd in fds:
                os.close(fd)
        # A timeout, cancellation or parent exit closes the client. Terminate
        # the whole command group, including background writers, on every exit.
        try:
            while proc.poll() is None and os.getppid() == parent:
                if select.select([link], [], [], 0.02)[0]:
                    break
        finally:
            try:
                os.killpg(proc.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            status = proc.wait()
        link.sendall(bytes([status if status >= 0 else 128 - status]))


def serve(tcp, shop, parent, session):
    import threading
    sys.path.insert(0, str(BASE))
    import guard
    fixed = (BASE / "shop.sb").read_text()
    listener = socket.socket(fileno=shop)

    def commands():
        while os.getppid() == parent:
            link, _ = listener.accept()
            # Let active workers reap their process groups on parent exit.
            threading.Thread(target=run, args=(link, parent, fixed), daemon=False).start()

    threading.Thread(target=commands, daemon=True).start()
    guard.relay(tcp, parent, Path(session))


if __name__ == "__main__":
    if sys.argv[1] == "serve":
        serve(*map(int, sys.argv[2:5]), sys.argv[5])
    elif sys.argv[1] == "client":
        try:
            sys.exit(client(*sys.argv[2:]))
        except (OSError, ValueError) as exc:
            sys.exit(f"Managed shell unavailable: {exc}")
    else:
        sys.exit("Expected a managed shell request")
