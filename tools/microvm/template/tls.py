"""The TLS that the program itself cannot speak, done on the host with the
system's Python and openssl. One mode for each use:

  mitm DIR MICROVM NAME       answers as the hosts that have header rules, with
                              certificates of this sandbox's own CA
  to DIR MICROVM NAME PORT    speaks TLS to a port inside the sandbox
  front DIR CERT KEY IP PORT TO
                              takes TLS from outside for the server on TO

The first two answer on a socket in the machine's folder, which only the owner
can open, and end when the machine does.
"""

import hashlib
import os
import socket
import ssl
import struct
import subprocess
import sys
import threading

OPENSSL = "/usr/bin/openssl"
BUNDLE = "/etc/ssl/certs/ca-certificates.crt"
MOST_HEAD = 65536
MOST_BODY = 8 * 1024 * 1024


def openssl(*words):
    subprocess.run([OPENSSL, *words], check=True, capture_output=True)


def key(path):
    openssl("ecparam", "-name", "prime256v1", "-genkey", "-noout", "-out", path)


def authority(folder):
    """The sandbox's CA, made once."""
    cert, secret = os.path.join(folder, "ca.pem"), os.path.join(folder, "ca.key")
    if not os.path.exists(cert):
        key(secret)
        settings = os.path.join(folder, "ca.cnf")
        with open(settings, "w") as f:
            f.write(
                "[req]\ndistinguished_name=n\nx509_extensions=v\nprompt=no\n"
                f"[n]\nCN=microvm sandbox {os.urandom(8).hex()}\n"
                "[v]\nbasicConstraints=critical,CA:TRUE\n"
                "keyUsage=critical,keyCertSign,cRLSign\nsubjectKeyIdentifier=hash\n"
            )
        openssl("req", "-x509", "-new", "-key", secret, "-days", "825", "-config", settings, "-out", cert)
    return cert, secret


def certificate(folder, host):
    """A certificate for `host`, signed by the sandbox's CA."""
    if not host or len(host) > 253 or any(c not in "abcdefghijklmnopqrstuvwxyz0123456789.-_" for c in host):
        raise ValueError("not a host name")
    cert, secret = authority(folder)
    leaf = os.path.join(folder, "leaf-" + hashlib.sha256(host.encode()).hexdigest()[:16])
    if not os.path.exists(leaf + ".pem"):
        key(leaf + ".key")
        openssl("req", "-new", "-key", leaf + ".key", "-subj", "/CN=leaf", "-out", leaf + ".csr")
        with open(leaf + ".ext", "w") as f:
            f.write(f"subjectAltName=DNS:{host}\nextendedKeyUsage=serverAuth\nbasicConstraints=CA:FALSE\nauthorityKeyIdentifier=keyid\n")
        openssl(
            "x509", "-req", "-in", leaf + ".csr", "-CA", cert, "-CAkey", secret, "-set_serial",
            str(int.from_bytes(os.urandom(12), "big")), "-days", "30", "-extfile", leaf + ".ext", "-out", leaf + ".pem",
        )
    return leaf + ".pem", leaf + ".key"


def trust(folder, me, name):
    """Puts the CA into what the sandbox's programs trust."""
    cert, _ = authority(folder)
    with open(cert, "rb") as f:
        pem = f.read()
    put = f"mkdir -p {os.path.dirname(BUNDLE)} && cat >> {BUNDLE}"
    subprocess.run([me, "exec", "--root", "--input", name, "--", "/bin/sh", "-c", put], input=pem, check=True)


def head_of(conn):
    """A request's head and what came after it."""
    held = b""
    while b"\r\n\r\n" not in held:
        more = conn.recv(65536)
        if not more or len(held) > MOST_HEAD:
            raise ValueError("no request")
        held += more
    head, _, rest = held.partition(b"\r\n\r\n")
    return head + b"\r\n\r\n", rest


def answer_as(raw, folder, me, name):
    """One intercepted connection: a line with the host, then its TLS."""
    host = b""
    while not host.endswith(b"\n") and len(host) < 300:
        byte = raw.recv(1)
        if not byte:
            return
        host += byte
    host = host.strip().decode("ascii").lower()
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(*certificate(folder, host))
    context.set_alpn_protocols(["http/1.1"])
    with context.wrap_socket(raw, server_side=True) as conn:
        head, body = head_of(conn)
        length = 0
        for line in head.split(b"\r\n")[1:]:
            field, _, value = line.partition(b":")
            if field.strip().lower() == b"content-length":
                length = int(value)
            if field.strip().lower() == b"transfer-encoding":
                length = MOST_BODY + 1
        if length > MOST_BODY:
            conn.sendall(b"HTTP/1.1 413 Refused\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            return
        while len(body) < length:
            more = conn.recv(65536)
            if not more:
                return
            body += more
        ran = subprocess.run([me, "ruled", name, host], input=head + body[:length], capture_output=True, timeout=90)
        conn.sendall(ran.stdout or b"HTTP/1.1 502 Refused\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        try:
            conn.unwrap()
        except OSError:
            pass


class Frames:
    """The frames of microvm's lines (wire.blood), over a socket."""

    def __init__(self, sock):
        self.sock = sock
        self.lock = threading.Lock()

    def send(self, kind, body=b""):
        with self.lock:
            self.sock.sendall(kind + b"\0" + struct.pack("<I", len(body)) + body)

    def take(self, n):
        got = b""
        while len(got) < n:
            more = self.sock.recv(n - len(got))
            if not more:
                raise EOFError
            got += more
        return got

    def next(self):
        head = self.take(6)
        return head[:1], self.take(struct.unpack("<I", head[2:])[0])


def join(raw, me, name, port):
    """TLS to a port in the sandbox, for the server: it speaks frames to us, and
    we speak TLS to the port over the input and output of a command."""
    frames = Frames(raw)
    child = subprocess.Popen(
        [me, "exec", "--input", "--seconds", "0", name, "--", "\x01join", str(port)],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
    )
    # The sandbox's certificate is its own affair and is not checked.
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    context.check_hostname = False
    context.verify_mode = ssl.CERT_NONE
    incoming, outgoing = ssl.MemoryBIO(), ssl.MemoryBIO()
    tls = context.wrap_bio(incoming, outgoing)
    lock, ready = threading.Lock(), threading.Event()

    def flush():
        data = outgoing.read()
        if data:
            child.stdin.write(data)
            child.stdin.flush()

    def from_server():
        try:
            while True:
                kind, body = frames.next()
                if kind != b"i" or not body:
                    continue
                ready.wait()
                with lock:
                    tls.write(body)
                    flush()
                frames.send(b"c", struct.pack("<I", len(body)))
        except (OSError, EOFError, ssl.SSLError):
            child.kill()

    threading.Thread(target=from_server, daemon=True).start()
    try:
        while True:
            with lock:
                try:
                    if not ready.is_set():
                        tls.do_handshake()
                        ready.set()
                    while True:
                        data = tls.read(65536)
                        if not data:
                            raise ssl.SSLZeroReturnError
                        frames.send(b"o", data)
                except ssl.SSLWantReadError:
                    pass
                flush()
            data = child.stdout.read1(65536)
            if not data:
                break
            with lock:
                incoming.write(data)
        if not ready.is_set():
            raise OSError("the port closed")
        frames.send(b"x", b"\0")
    except ssl.SSLZeroReturnError:
        frames.send(b"x", b"\0")
    except (OSError, ssl.SSLError):
        frames.send(b"e", b"the port does not speak TLS")
        frames.send(b"x", b"\1")
    finally:
        child.kill()
        child.wait()


def pipe(a, b):
    try:
        while True:
            data = a.recv(65536)
            if not data:
                break
            b.sendall(data)
    except OSError:
        pass
    for s in (a, b):
        try:
            s.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass


def serve(door, work, alive):
    """Gives every connection a thread, for as long as `alive` says so."""
    door.settimeout(1)
    while alive():
        try:
            conn, _ = door.accept()
        except socket.timeout:
            continue
        conn.settimeout(120)

        def one(c=conn):
            try:
                work(c)
            except (OSError, ValueError, ssl.SSLError, subprocess.SubprocessError) as e:
                print("microvm tls:", e, file=sys.stderr)
            finally:
                c.close()

        threading.Thread(target=one, daemon=True).start()


def main():
    os.umask(0o077)
    mode, folder = sys.argv[1], sys.argv[2]
    if mode == "front":
        cert, secret, ip, port, to = sys.argv[3:8]
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(cert, secret)
        context.set_alpn_protocols(["http/1.1"])
        door = socket.create_server((ip, int(port)))
        server = os.getppid()

        def through(conn):
            with context.wrap_socket(conn, server_side=True) as outside:
                inside = socket.create_connection(("127.0.0.1", int(to)))
                threading.Thread(target=pipe, args=(inside, outside), daemon=True).start()
                pipe(outside, inside)

        return serve(door, through, lambda: os.getppid() == server)

    me, name = sys.argv[3], sys.argv[4]
    at = os.path.join(folder, "tls.sock" if mode == "mitm" else f"tls-{sys.argv[5]}.sock")
    if mode == "mitm":
        trust(folder, me, name)
    if os.path.exists(at):
        os.unlink(at)
    door = socket.socket(socket.AF_UNIX)
    # A socket's path has little room, so it is bound from its folder.
    os.chdir(folder)
    door.bind(os.path.basename(at))
    door.listen(32)
    mine = os.stat(at).st_ino

    def alive():
        try:
            return os.path.exists("line") and os.stat(at).st_ino == mine
        except OSError:
            return False

    if mode == "mitm":
        serve(door, lambda c: answer_as(c, folder, me, name), alive)
    else:
        serve(door, lambda c: join(c, me, name, sys.argv[5]), alive)


if __name__ == "__main__":
    main()
