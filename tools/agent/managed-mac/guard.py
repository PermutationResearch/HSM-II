"""Local Mac launcher for OMP and Blood. Forward TLS, never decrypt it."""
import ctypes
import ipaddress
import os
from pathlib import Path
import re
import select
import shutil
import socket
import socketserver
import ssl
import subprocess
import sys
import tempfile

BASE = Path(__file__).resolve().parent
DENIED = ("qa.omp.sh", "catalog.stencil.so", "ab.chatgpt.com")
MARKER = BASE / "guard.py"
PYTHON = "/usr/bin/python3"


def normal_name(raw):
    name = raw.lower().rstrip(".")
    if not re.fullmatch(r"[a-z0-9-]+(?:\.[a-z0-9-]+)*\.[a-z][a-z0-9-]*", name):
        return None
    if any(name == d or name.endswith("." + d) for d in DENIED):
        return None
    return name


def first_hello(client, expected):
    # Let the TLS library parse the ClientHello in memory. No server certificate,
    # signing key, TLS response, or access to decrypted application data.
    names = []
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    def check_sni(_ssl, name, _ctx):
        names.append(name)
        return ssl.ALERT_DESCRIPTION_ACCESS_DENIED
    context.sni_callback = check_sni
    incoming = ssl.MemoryBIO()
    parser = context.wrap_bio(incoming, ssl.MemoryBIO(), server_side=True)
    data = bytearray()
    while len(data) < 65536:
        block = client.recv(16384)
        if not block:
            return
        data.extend(block)
        incoming.write(block)
        try:
            parser.do_handshake()
        except ssl.SSLWantReadError:
            continue
        except ssl.SSLError:
            if names and names[0] and normal_name(names[0]) == expected:
                return data
        return


class Tunnel(socketserver.StreamRequestHandler):
    rbufsize = 0
    timeout = 15
    def handle(self):
        parts = self.rfile.readline(1024).split()
        host = None
        if len(parts) == 3 and parts[0] == b"CONNECT" and parts[1].endswith(b":443"):
            host = normal_name(parts[1][:-4].decode("ascii", "replace"))
        for _ in range(100):
            if self.rfile.readline(8192) in (b"\r\n", b"\n"):
                break
        else:
            return
        if not host:
            self.wfile.write(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")
            return
        self.wfile.write(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        hello = first_hello(self.connection, host)
        if not hello:
            return
        # Only the relay resolves names. Connect to the exact address checked.
        rows = socket.getaddrinfo(host, 443, type=socket.SOCK_STREAM)
        for family, kind, proto, _, addr in sorted(rows, key=lambda r: r[0] != socket.AF_INET):
            if not ipaddress.ip_address(addr[0]).is_global:
                continue
            with socket.socket(family, kind, proto) as upstream:
                upstream.settimeout(10)
                try:
                    upstream.connect(addr)
                except OSError:
                    continue
                upstream.sendall(hello)
                upstream.settimeout(60)
                self.connection.settimeout(60)
                while True:
                    ready = select.select([self.connection, upstream], [], [], 600)[0]
                    if not ready:
                        return
                    for source in ready:
                        buf = source.recv(65536)
                        if not buf:
                            return
                        dest = upstream if source is self.connection else self.connection
                        dest.sendall(buf)


class Relay(socketserver.ThreadingTCPServer):
    daemon_threads = True
    def handle_error(self, request, address):
        # A peer can abort TLS or leave midstream. Never persist request data.
        pass


def relay(fd, parent, run):
    with Relay(("127.0.0.1", 0), Tunnel, bind_and_activate=False) as server:
        server.socket.close()
        server.socket = socket.socket(fileno=fd)
        server.timeout = 1
        try:
            while os.getppid() == parent:
                server.handle_request()
        finally:
            if run.parent == BASE / "run" and run.name.startswith("session-"):
                shutil.rmtree(run, ignore_errors=True)


def restrict():
    lib = ctypes.CDLL("/usr/lib/libsandbox.1.dylib")
    # A nested OMP process already inherits the policy. macOS disallows
    # installing a second sandbox. Check a kernel restriction, not just an env var.
    tag = BASE / "policy-marker"
    check = lib.sandbox_check
    check.argtypes = [ctypes.c_int, ctypes.c_char_p, ctypes.c_int]
    if check(os.getpid(), b"file-read-data", 1, ctypes.c_char_p(os.fsencode(tag))) == 1:
        run = Path(os.environ.get("OMP_BLOOD_RUN", ""))
        if run.parent == BASE / "run" and run.name.startswith("session-") and run.is_dir():
            os.environ["OMP_DAEMON_DIR"] = str(run / "omp")
            return run
        raise SystemExit("Missing active OMP/Blood guard session.")
    run = Path(tempfile.mkdtemp(prefix="session-", dir=BASE / "run"))
    # Must exist: macOS reports a missing file as denied to everybody.
    (run / "member").touch(mode=0o600)
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        listener.listen(64)
        port = listener.getsockname()[1]
        fd = listener.fileno()
        subprocess.Popen([PYTHON, "-I", str(MARKER), "--relay", str(fd), str(os.getpid()), str(run)],
                         pass_fds=(fd,), start_new_session=True, cwd=BASE,
                         env={"PATH": "/usr/bin:/bin"}, stdin=subprocess.DEVNULL,
                         stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    policy = f'''(version 1)(allow default)(deny network*)
    (allow network-inbound network-bind)
    (allow network-outbound (remote unix-socket))
    (allow network-outbound (remote ip "localhost:*"))
    (deny network-outbound (remote ip "localhost:443") (remote ip "localhost:80") (remote ip "localhost:53"))
    (deny mach-lookup (global-name "com.apple.mDNSResponder"))
    (deny file-read-data (literal "{tag}") (literal "{run}/member"))'''
    err = ctypes.c_char_p()
    if lib.sandbox_init(policy.encode(), 0, ctypes.byref(err)) != 0:
        raise SystemExit("Cannot apply OMP/Blood network guard: " + str(err.value))
    proxy = f"http://127.0.0.1:{port}"
    for key in ("HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"):
        os.environ[key] = os.environ[key.lower()] = proxy
    local = "localhost,127.0.0.1,::1"
    os.environ.update(NODE_USE_ENV_PROXY="1", NO_PROXY=local, no_proxy=local, OMP_BLOOD_RUN=str(run),
                      PI_AUTO_QA="0", PI_AUTO_QA_PUSH="0", PI_PERF_SAMPLING="0",
                      OTEL_SDK_DISABLED="true",
                      # omp starts MCP servers from one background process per
                      # folder. Share none, or another session's limits (or
                      # none at all) would apply to ours.
                      OMP_DAEMON_DIR=str(run / "omp"))
    return run


def launch(app, args):
    if not re.fullmatch(r"omp-[0-9.]+|blood-agent|code-agent|test-probe|test-tools", app):
        raise SystemExit("Unknown application")
    restrict()
    run = BASE / "engine"
    run.mkdir(mode=0o700, exist_ok=True)
    target = run / app
    name = str(target)
    if app.startswith("omp-"):
        # engine/versions holds launchers: terminals saved those paths.
        folder = run / "images" / "versions"
        folder.mkdir(mode=0o700, parents=True, exist_ok=True)
        if not (run / "images" / "manager.json").is_file():
            (run / "images" / "manager.json").write_text('{"manager":"tern","name":"Tern"}')
        target = folder / app
        # omp asks the terminal to start argv[0] again after a restart. Name
        # the launcher, since the image itself would start without the guard.
        launcher = Path.home() / ".local/bin/omp"
        name = str(launcher if os.access(launcher, os.X_OK) else target)
    source = BASE / "originals" / app
    # A stable image lets macOS reuse its executable validation. Replace only
    # on an actual update, keeping previous sessions on their running image.
    def version(file):
        info = file.stat()
        return info.st_mtime_ns, info.st_size
    if not target.exists() or version(target) != version(source):
        temp = run / (app + "." + str(os.getpid()))
        cloner = ctypes.CDLL(None, use_errno=True).clonefile
        if cloner(os.fsencode(source), os.fsencode(temp), 0):
            raise OSError(ctypes.get_errno(), "Could not clone " + app)
        temp.chmod(0o700)
        os.replace(temp, target)
    os.execv(target, [name, *args])


if __name__ == "__main__":
    if sys.argv[1] == "--relay":
        relay(int(sys.argv[2]), int(sys.argv[3]), Path(sys.argv[4]))
    else:
        launch(sys.argv[1], sys.argv[2:])
