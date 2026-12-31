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


def authorized(link, parent, session):
    # Darwin LOCAL_PEERPID. The session's policy denies its member file, and a
    # process can neither shed a policy nor join one. This also holds for MCP
    # servers that Codex or omp's detached background process starts.
    import ctypes
    pid = link.getsockopt(0, 2)
    sandbox = ctypes.CDLL("/usr/lib/libsandbox.1.dylib").sandbox_check
    sandbox.argtypes = [ctypes.c_int, ctypes.c_char_p, ctypes.c_int]
    member = Path(session) / "member"
    if not member.is_file():
        return False  # macOS reports a missing file as denied to everybody.
    marker = ctypes.c_char_p(os.fsencode(member))
    return sandbox(pid, b"file-read-data", 1, marker) == 1 and os.getppid() == parent


def relayed(option, config):
    """Whether commands may use the relay: --network, else the person's setting."""
    if option:
        return option == "all"
    try:
        return json.loads(config.read_text())["chat"]["network"] == "all"
    except (OSError, ValueError, KeyError, TypeError):
        return False


def issue_kit(home):
    """Read operator-approved paths and values only from the initial relay environment."""
    variables = json.loads(os.environ.get("AGENT_SHOP_ENV", "{}"))
    if not isinstance(variables, dict):
        raise ValueError("invalid issue environment")
    protected = set(ENV) | {"HOME", "SHELL", "TMPDIR", "BASH_ENV", "ENV", "IFS", "ZDOTDIR"}
    allowed = {k: v for k, v in variables.items()
               if isinstance(v, str) and k.isascii() and k.isidentifier()
               and k not in protected and not k.startswith(("DYLD_", "LD_", "OMP_", "AGENT_"))}
    cache_paths = []
    for raw in os.environ.get("AGENT_SHOP_ALSO", "").splitlines():
        path = Path(raw)
        if (not path.is_absolute() or not path.is_dir() or path.resolve() != path
                or path == home or path in home.parents or path == BASE
                or BASE in path.parents or path in BASE.parents
                or raw not in allowed.values()):
            raise ValueError("invalid shared cache")
        cache_paths.append(raw)
    return allowed, cache_paths


def confined(fixed, request, fds, port):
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
    variables, caches = issue_kit(Path(home))
    # Insert cache grants immediately after the default write denial.
    # All existing protected-path and network restrictions still take precedence.
    boundary = "(deny file-write*)"
    grants = "".join(f'(allow file-write* (subpath (param "CACHE{i}")))\n'
                     for i in range(len(caches)) if mode == "write")
    profile = fixed.replace(boundary, boundary + "\n" + grants, 1)
    if mode == "read":
        profile += '(deny file-write* (subpath (param "ROOT")))\n'
    params = {"ROOT": root, "SCRATCH": scratch, "HOME": home}
    if mode == "write":
        params.update({f"CACHE{i}": path for i, path in enumerate(caches)})
    for index, path in enumerate([*closed, str(BASE)]):
        key = f"CLOSED{index}"
        params[key] = path
        profile += f'(deny file-read* file-write* (subpath (param "{key}")))\n'
    # The normal file rules hide .env contents but still allow truncation.
    profile += r'(deny file-write* (regex #"/\.env(\.[^/]*)?$"))'
    # No direct connection, local socket or DNS. At most the relay, as omp's
    # commands have: HTTPS only, and never to the names guard.py denies.
    profile += '(deny network*)(deny mach-lookup (global-name "com.apple.mDNSResponder"))'
    if port:
        profile += f'(allow network-outbound (remote ip "localhost:{port}"))'
    args = ["/usr/bin/sandbox-exec", "-p", profile]
    for key, value in params.items():
        args.extend(["-D", f"{key}={value}"])
    clean = {k: env[k] for k in ENV if k in env}
    clean.update({k: v.replace("$SCRATCH", scratch) for k, v in variables.items()})
    clean.update(HOME=home, TMPDIR=scratch, SHELL="/bin/bash")
    if port:
        for key in ("HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"):
            clean[key] = clean[key.lower()] = f"http://127.0.0.1:{port}"
        clean["NODE_USE_ENV_PROXY"] = "1"
    return subprocess.Popen(args + words, cwd=root, env=clean, start_new_session=True,
                            stdin=fds[0], stdout=fds[1], stderr=fds[2], close_fds=True)


def run(link, parent, fixed, session, port):
    import select
    import signal
    with link:
        link.settimeout(5)
        if not authorized(link, parent, session):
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
            proc = confined(fixed, json.loads(exact(link, size)), fds, port)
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


def serve(tcp, shop, parent, session, option):
    import threading
    sys.path.insert(0, str(BASE))
    import guard
    fixed = (BASE / "shop.sb").read_text()
    listener = socket.socket(fileno=shop)
    port = 0
    if relayed(option, Path.home() / ".config/agent/config.json"):
        with socket.socket(fileno=os.dup(tcp)) as relay:
            port = relay.getsockname()[1]

    def commands():
        while os.getppid() == parent:
            link, _ = listener.accept()
            # Let active workers reap their process groups on parent exit.
            threading.Thread(target=run, args=(link, parent, fixed, session, port), daemon=False).start()

    threading.Thread(target=commands, daemon=True).start()
    guard.relay(tcp, parent, Path(session))


if __name__ == "__main__":
    if sys.argv[1] == "serve":
        serve(*map(int, sys.argv[2:5]), *sys.argv[5:7])
    elif sys.argv[1] == "client":
        try:
            sys.exit(client(*sys.argv[2:]))
        except (OSError, ValueError) as exc:
            sys.exit(f"Managed shell unavailable: {exc}")
    else:
        sys.exit("Expected a managed shell request")
