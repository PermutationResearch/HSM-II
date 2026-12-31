"""The TLS that the program itself cannot speak, done on the host with the
system's Python and openssl. One mode for each use:

  mitm DIR MICROVM NAME       answers as the hosts that have header rules, with
                              certificates of this sandbox's own CA
  to DIR MICROVM NAME PORT    speaks TLS to a port inside the sandbox
  front DIR CERT KEY IP PORT TO
                              takes TLS from outside for the server on TO, which
                              speaks HTTP/1.1; HTTP/2 is translated here

The first two answer on a socket in the machine's folder, which only the owner
can open, and end when the machine does.
"""

import base64
import ctypes
import ctypes.util
import hashlib
import http.client
import os
import queue
import re
import select
import socket
import ssl
import struct
import subprocess
import sys
import threading

OPENSSL = "/usr/bin/openssl"
BUNDLE = "/etc/ssl/certs/ca-certificates.crt"
MOST_HEAD = 65536
# A connection that says nothing for this long is closed.
IDLE = 600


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


class Reader:
    """One side of an HTTP/1.1 connection: heads and lines are taken in whole,
    bodies go on as they come."""

    def __init__(self, sock):
        self.sock, self.held = sock, b""

    def fill(self):
        more = self.sock.recv(65536)
        self.held += more
        return bool(more)

    def until(self, mark):
        """Through `mark`; None when the side closed between two messages."""
        while mark not in self.held:
            if len(self.held) > MOST_HEAD:
                raise ValueError("too long a head")
            if not self.fill():
                if self.held:
                    raise ValueError("cut short")
                return None
        end = self.held.index(mark) + len(mark)
        got, self.held = self.held[:end], self.held[end:]
        return got

    def line(self):
        got = self.until(b"\r\n")
        if got is None:
            raise ValueError("cut short")
        return got

    def copy(self, to, n):
        while n:
            if not self.held and not self.fill():
                raise ValueError("cut short")
            part, self.held = self.held[:n], self.held[n:]
            to.sendall(part)
            n -= len(part)

    def copy_chunks(self, to):
        while True:
            line = self.line()
            size = line.split(b";")[0].strip()
            if not re.fullmatch(rb"[0-9a-fA-F]{1,15}", size):
                raise ValueError("a chunk without its size")
            to.sendall(line)
            if int(size, 16) == 0:
                # The trailers, then the empty line.
                while line != b"\r\n":
                    line = self.line()
                    to.sendall(line)
                return
            self.copy(to, int(size, 16))
            if self.line() != b"\r\n":
                raise ValueError("a chunk longer than it says")
            to.sendall(b"\r\n")

    def copy_rest(self, to):
        to.sendall(self.held)
        self.held = b""
        pipe(self.sock, to)


def message(head):
    """The first line of a head, its fields, and how its body ends: chunked, so
    many bytes, or neither. A head that two readers could take differently is
    refused."""
    first, *lines = head[:-4].split(b"\r\n")
    fields = {}
    for line in lines:
        name, colon, value = line.partition(b":")
        if not colon or name != name.strip() or b"\n" in line or b"\r" in line:
            raise ValueError("a header that is not one")
        fields.setdefault(name.lower(), []).append(value.strip())
    coded = b",".join(fields.get(b"transfer-encoding", [])).lower()
    lengths = set(fields.get(b"content-length", []))
    if len(lengths) > 1 or (coded and lengths):
        raise ValueError("two lengths")
    length = None
    if lengths:
        said = lengths.pop()
        if not re.fullmatch(rb"[0-9]{1,18}", said):
            raise ValueError("a length that is no number")
        length = int(said)
    closes = b"close" in b",".join(fields.get(b"connection", [])).lower() or b"HTTP/1.0" in first
    return first, fields, coded, length, closes


def reach(ip, host):
    context = ssl.create_default_context()
    context.set_alpn_protocols(["http/1.1"])
    plain = quick(socket.create_connection((ip, 443), timeout=30))
    plain.settimeout(IDLE)
    try:
        return context.wrap_socket(plain, server_hostname=host)
    except (OSError, ssl.SSLError):
        plain.close()
        raise


def refuse(conn, status, why):
    conn.sendall(f"HTTP/1.1 {status} Refused\r\nContent-Type: text/plain\r\nContent-Length: {len(why) + 1}\r\nConnection: close\r\n\r\n{why}\n".encode())


def requests(conn, me, name, host, once):
    """The requests of one connection, each put to the rules as it comes, sent on
    over TLS with what they add, and answered as the answer comes. With `once`
    the connection ends after the first answer."""
    asked, outside, at, answered = Reader(conn), None, None, None
    try:
        while True:
            head = asked.until(b"\r\n\r\n")
            if head is None:
                return
            first, fields, coded, length, closes = message(head)
            if coded and coded != b"chunked":
                return refuse(conn, 400, "a request body is chunked or has a length")
            if b"100-continue" in b",".join(fields.get(b"expect", [])).lower():
                conn.sendall(b"HTTP/1.1 100 Continue\r\n\r\n")
            ran = subprocess.run([me, "ruled", name, host], input=head, capture_output=True, timeout=30).stdout
            if not ran or ran.startswith(b"HTTP/"):
                return conn.sendall(ran) if ran else refuse(conn, 502, "the header rules cannot be applied")
            ip, _, sent = ran.partition(b"\n")
            ip = ip.decode()
            # One that has been still may have been closed at the far end: a
            # request without a body is then asked once more, over a new one.
            fresh = outside is None or ip != at
            while True:
                if fresh:
                    if outside:
                        outside.close()
                    try:
                        outside, at = reach(ip, host), ip
                    except (OSError, ssl.SSLError):
                        return refuse(conn, 502, f"{host} did not answer over HTTPS")
                    answered = Reader(outside)
                try:
                    outside.sendall(sent)
                    if coded:
                        asked.copy_chunks(outside)
                    elif length:
                        asked.copy(outside, length)
                    answer = answered.until(b"\r\n\r\n")
                except (OSError, ssl.SSLError):
                    answer = None
                if answer is not None:
                    break
                if fresh or coded or length:
                    return refuse(conn, 502, f"{host} did not answer over HTTPS")
                fresh = True
            while True:
                top, its, coded, length, ends = message(answer)
                status = int(top.split(b" ", 2)[1])
                if once and status >= 200:
                    answer = re.sub(rb"(?i)\r\nconnection:[^\r]*", b"", answer)[:-2] + b"Connection: close\r\n\r\n"
                conn.sendall(answer)
                if status == 101:
                    # No longer HTTP: what comes goes on, both ways.
                    outside.settimeout(None)
                    conn.settimeout(None)
                    outside.sendall(asked.held)
                    threading.Thread(target=pipe, args=(conn, outside), daemon=True).start()
                    return answered.copy_rest(conn)
                if status >= 200:
                    break
                answer = answered.until(b"\r\n\r\n")
                if answer is None:
                    return
            if not (first.startswith(b"HEAD ") or status in (204, 304)):
                if coded.endswith(b"chunked"):
                    answered.copy_chunks(conn)
                elif length is not None and not coded:
                    answered.copy(conn, length)
                else:
                    return answered.copy_rest(conn)
            if once or closes or ends:
                return
    finally:
        if outside:
            outside.close()


def answer_as(raw, folder, me, name):
    """One connection to a host with header rules: a line with the host, then
    its TLS; or "plain HOST" from the proxy, for a request asked with http://."""
    line = b""
    while not line.endswith(b"\n") and len(line) < 300:
        byte = raw.recv(1)
        if not byte:
            return
        line += byte
    words = line.decode("ascii").split()
    host = words[-1].lower()
    raw.settimeout(IDLE)
    if words[0] == "plain":
        return requests(raw, me, name, host, once=True)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(*certificate(folder, host))
    lib = hpack()
    # HTTP/1.1 stays the default so a client that offers both still talks to
    # `requests`. A client that speaks only HTTP/2 is taken by `mitm_h2`.
    context.set_alpn_protocols(["http/1.1", "h2"] if lib else ["http/1.1"])
    with context.wrap_socket(raw, server_side=True) as conn:
        if lib and conn.selected_alpn_protocol() == "h2":
            mitm_h2(conn, me, name, host, lib)
        else:
            requests(conn, me, name, host, once=False)
        try:
            conn.unwrap()
        except OSError:
            pass


def mitm_h2(conn, me, name, host, lib):
    """HTTP/2 on a host with header rules: each stream becomes one HTTP/1.1
    request for `requests`, and the answer is written back as HTTP/2."""
    preface = b""
    while len(preface) < len(PREFACE):
        chunk = conn.recv(len(PREFACE) - len(preface))
        if not chunk:
            return
        preface += chunk
    if preface != PREFACE:
        return
    headers = Headers(lib)
    held = b""
    conn.sendall(struct.pack(">I", 0)[1:] + bytes([SETTINGS, 0]) + struct.pack(">I", 0))
    while True:
        while len(held) < 9:
            chunk = conn.recv(65536)
            if not chunk:
                return
            held += chunk
        length = int.from_bytes(held[0:3], "big")
        kind, flags, stream = held[3], held[4], int.from_bytes(held[5:9], "big") & 0x7FFFFFFF
        while len(held) < 9 + length:
            chunk = conn.recv(65536)
            if not chunk:
                return
            held += chunk
        payload, held = held[9 : 9 + length], held[9 + length :]
        if kind == SETTINGS and not (flags & ACK):
            conn.sendall(struct.pack(">I", 0)[1:] + bytes([SETTINGS, ACK]) + struct.pack(">I", 0))
        elif kind == PING and not (flags & ACK):
            conn.sendall(struct.pack(">I", len(payload))[1:] + bytes([PING, ACK]) + struct.pack(">I", 0) + payload)
        elif kind == HEADERS and stream:
            fields = headers.read(payload)
            method = path = "GET"
            extra = []
            body = b""
            for n, v in fields:
                if n == ":method":
                    method = v
                elif n == ":path":
                    path = v
                elif not n.startswith(":"):
                    extra.append((n, v))
            if not (flags & END_STREAM):
                while True:
                    while len(held) < 9:
                        chunk = conn.recv(65536)
                        if not chunk:
                            break
                        held += chunk
                    if len(held) < 9:
                        break
                    dlen = int.from_bytes(held[0:3], "big")
                    dkind, dflags, dstream = held[3], held[4], int.from_bytes(held[5:9], "big") & 0x7FFFFFFF
                    while len(held) < 9 + dlen:
                        chunk = conn.recv(65536)
                        if not chunk:
                            break
                        held += chunk
                    data, held = held[9 : 9 + dlen], held[9 + dlen :]
                    if dkind == DATA and dstream == stream:
                        body += data
                        if dflags & END_STREAM:
                            break
            lines = [f"{method} {path} HTTP/1.1", f"Host: {host}"]
            for n, v in extra:
                if n.lower() not in HOP:
                    lines.append(f"{n}: {v}")
            if body:
                lines.append(f"Content-Length: {len(body)}")
            raw = ("\r\n".join(lines) + "\r\n\r\n").encode("latin-1") + body
            left, right = socket.socketpair()
            worker = threading.Thread(target=lambda: requests(right, me, name, host, once=True), daemon=True)
            worker.start()
            left.sendall(raw)
            left.shutdown(socket.SHUT_WR)
            answer = b""
            while True:
                chunk = left.recv(65536)
                if not chunk:
                    break
                answer += chunk
            left.close()
            worker.join(timeout=30)
            head, _, rest = answer.partition(b"\r\n\r\n")
            status = "200"
            out = [(":status", status)]
            first = head.split(b"\r\n", 1)[0].decode("latin-1", "replace").split()
            if len(first) >= 2:
                out = [(":status", first[1])]
            for line in head.split(b"\r\n")[1:]:
                if b":" in line:
                    k, v = line.split(b":", 1)
                    key = k.decode("latin-1").strip().lower()
                    if key not in HOP:
                        out.append((key, v.decode("latin-1").strip()))
            block = block_of(out)
            conn.sendall(struct.pack(">I", len(block))[1:] + bytes([HEADERS, END_HEADERS | (0 if rest else END_STREAM)]) + struct.pack(">I", stream) + block)
            if rest:
                conn.sendall(struct.pack(">I", len(rest))[1:] + bytes([DATA, END_STREAM]) + struct.pack(">I", stream) + rest)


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


def quick(sock):
    """Small pieces go out at once, not when the last one has been taken."""
    sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
    return sock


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


def tunnel(plain, sealed):
    """Both ways between a plain connection and a TLS one, in one thread: an SSL
    object must not be read by one thread while another writes to it."""
    plain.settimeout(None)
    sealed.setblocking(False)
    out = b""
    try:
        while True:
            # What TLS has decrypted already does not show on the socket.
            wait = 0 if sealed.pending() else None
            ready, _, _ = select.select([sealed] + ([] if out else [plain]), [sealed] if out else [], [], wait)
            if sealed in ready or sealed.pending():
                try:
                    data = sealed.recv(65536)
                    if not data:
                        break
                    plain.sendall(data)
                except (ssl.SSLWantReadError, ssl.SSLWantWriteError):
                    pass
            if plain in ready:
                out = plain.recv(65536)
                if not out:
                    break
            if out:
                try:
                    out = out[sealed.send(out) :]
                except (ssl.SSLWantReadError, ssl.SSLWantWriteError):
                    pass
    except (OSError, ValueError):
        pass
    for s in (plain, sealed):
        try:
            s.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass


# HTTP/2 (RFC 9113). Each stream is one HTTP/1.1 request to the server. The
# compression of headers (HPACK) is the system's own libnghttp2.

DATA, HEADERS, RESET, SETTINGS, PING, GOAWAY, WINDOW, CONTINUATION = 0, 1, 3, 4, 6, 7, 8, 9
END_STREAM, ACK, END_HEADERS, PADDED, PRIORITY = 1, 1, 4, 8, 32
PREFACE = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n"
FRAME = 16384
WINDOW_SIZE = 65535
MOST_STREAMS = 100
# What belongs to one HTTP/1.1 connection and has no place in HTTP/2.
HOP = {"connection", "keep-alive", "proxy-connection", "transfer-encoding", "upgrade", "te", "host"}


class Field(ctypes.Structure):
    _fields_ = [
        ("name", ctypes.POINTER(ctypes.c_uint8)),
        ("value", ctypes.POINTER(ctypes.c_uint8)),
        ("namelen", ctypes.c_size_t),
        ("valuelen", ctypes.c_size_t),
        ("flags", ctypes.c_uint8),
    ]


def hpack():
    """libnghttp2's decoder, or None where the system has none."""
    for name in (ctypes.util.find_library("nghttp2"), "/usr/lib/libnghttp2.dylib", "libnghttp2.so.14"):
        try:
            lib = ctypes.CDLL(name) if name else None
        except OSError:
            continue
        if lib:
            lib.nghttp2_hd_inflate_hd2.restype = ctypes.c_ssize_t
            lib.nghttp2_hd_inflate_hd2.argtypes = [
                ctypes.c_void_p, ctypes.POINTER(Field), ctypes.POINTER(ctypes.c_int),
                ctypes.c_char_p, ctypes.c_size_t, ctypes.c_int,
            ]
            for f in (lib.nghttp2_hd_inflate_end_headers, lib.nghttp2_hd_inflate_del):
                f.argtypes = [ctypes.c_void_p]
            return lib
    return None


class Headers:
    """One connection's table of headers seen."""

    def __init__(self, lib):
        self.lib = lib
        self.state = ctypes.c_void_p()
        if lib.nghttp2_hd_inflate_new(ctypes.byref(self.state)):
            raise OSError("no decoder")

    def read(self, block):
        out, size = [], 0
        field, flags = Field(), ctypes.c_int()
        while True:
            flags.value = 0
            used = self.lib.nghttp2_hd_inflate_hd2(self.state, field, ctypes.byref(flags), block, len(block), 1)
            if used < 0:
                raise ValueError("headers that cannot be read")
            block = block[used:]
            if flags.value & 2:
                name = ctypes.string_at(field.name, field.namelen).decode("latin-1")
                value = ctypes.string_at(field.value, field.valuelen).decode("latin-1")
                size += len(name) + len(value)
                if size > MOST_HEAD:
                    raise ValueError("headers too large")
                out.append((name, value))
            if flags.value & 1 or (not flags.value & 2 and not block):
                self.lib.nghttp2_hd_inflate_end_headers(self.state)
                return out

    def __del__(self):
        self.lib.nghttp2_hd_inflate_del(self.state)


def text_of(data):
    """A string of a header block: its length on a 7-bit prefix, not compressed."""
    n, head = len(data), bytearray()
    if n < 127:
        head.append(n)
    else:
        head.append(127)
        n -= 127
        while n >= 128:
            head.append(n % 128 + 128)
            n //= 128
        head.append(n)
    return bytes(head) + data


def block_of(fields):
    return b"".join(b"\0" + text_of(n.encode("latin-1")) + text_of(v.encode("latin-1")) for n, v in fields)


class Stream:
    def __init__(self, window):
        self.body = queue.Queue()
        self.window = window
        self.gone = False
        self.over = False
        self.inside = None


class Two:
    """One HTTP/2 connection. This thread reads the frames; each stream has a
    thread of its own. TLS goes through memory, so that one lock is enough."""

    def __init__(self, sock, context, to, lib):
        self.sock, self.to = sock, to
        self.incoming, self.outgoing = ssl.MemoryBIO(), ssl.MemoryBIO()
        self.tls = context.wrap_bio(self.incoming, self.outgoing, server_side=True)
        self.lock, self.writing = threading.Lock(), threading.Lock()
        self.room = threading.Condition()
        self.window, self.first_window, self.frame = WINDOW_SIZE, WINDOW_SIZE, FRAME
        self.streams, self.last, self.held = {}, 0, b""
        self.headers = Headers(lib)

    def flush(self):
        with self.writing:
            data = self.outgoing.read()
            if data:
                self.sock.sendall(data)

    def send(self, kind, flags, stream, payload=b""):
        with self.lock:
            self.tls.write(struct.pack(">I", len(payload))[1:] + bytes([kind, flags]) + struct.pack(">I", stream) + payload)
        self.flush()

    def more(self):
        """What has come, decrypted, onto `held`."""
        while True:
            got = []
            with self.lock:
                try:
                    while True:
                        data = self.tls.read(65536)
                        if not data:
                            raise EOFError
                        got.append(data)
                except ssl.SSLWantReadError:
                    pass
                except ssl.SSLZeroReturnError:
                    raise EOFError
            self.flush()
            if got:
                self.held += b"".join(got)
                return
            raw = self.sock.recv(65536)
            if not raw:
                raise EOFError
            with self.lock:
                self.incoming.write(raw)

    def take(self, n):
        while len(self.held) < n:
            self.more()
        out, self.held = self.held[:n], self.held[n:]
        return out

    def next(self):
        head = self.take(9)
        length = int.from_bytes(head[:3], "big")
        if length > FRAME:
            raise ValueError("a frame too large")
        return head[3], head[4], int.from_bytes(head[5:], "big") & 0x7FFFFFFF, self.take(length)

    def handshake(self):
        while True:
            with self.lock:
                try:
                    self.tls.do_handshake()
                    done = True
                except ssl.SSLWantReadError:
                    done = False
            self.flush()
            if done:
                return
            raw = self.sock.recv(65536)
            if not raw:
                raise EOFError
            self.incoming.write(raw)

    def run(self):
        if self.take(len(PREFACE)) != PREFACE:
            raise ValueError("not HTTP/2")
        self.send(SETTINGS, 0, 0, struct.pack(">HI", 3, MOST_STREAMS))
        while True:
            kind, flags, stream, payload = self.next()
            if kind == SETTINGS and not flags & ACK:
                for at in range(0, len(payload) - 5, 6):
                    which, value = struct.unpack(">HI", payload[at : at + 6])
                    with self.room:
                        if which == 4:
                            for s in self.streams.values():
                                s.window += value - self.first_window
                            self.first_window = value
                        elif which == 5:
                            self.frame = max(FRAME, min(value, 1 << 20))
                        self.room.notify_all()
                self.send(SETTINGS, ACK, 0)
            elif kind == PING and not flags & ACK:
                self.send(PING, ACK, 0, payload)
            elif kind == WINDOW and len(payload) == 4:
                grown = int.from_bytes(payload, "big") & 0x7FFFFFFF
                with self.room:
                    if not stream:
                        self.window += grown
                    elif stream in self.streams:
                        self.streams[stream].window += grown
                    self.room.notify_all()
            elif kind == RESET:
                self.drop(stream)
            elif kind == HEADERS:
                if flags & PADDED:
                    payload = payload[1 : len(payload) - payload[0]]
                if flags & PRIORITY:
                    payload = payload[5:]
                block, ends = payload, flags & END_HEADERS
                while not ends:
                    k, f, at, payload = self.next()
                    if k != CONTINUATION or at != stream or len(block) > MOST_HEAD:
                        raise ValueError("headers broke off")
                    block, ends = block + payload, f & END_HEADERS
                self.start(stream, self.headers.read(block), bool(flags & END_STREAM))
            elif kind == DATA:
                counted = len(payload)
                if flags & PADDED:
                    payload = payload[1 : len(payload) - payload[0]]
                s = self.streams.get(stream)
                if s and not s.over:
                    s.body.put((payload, counted, bool(flags & END_STREAM)))
                    s.over = bool(flags & END_STREAM)
                elif counted:
                    self.send(WINDOW, 0, 0, struct.pack(">I", counted))
            elif kind == GOAWAY:
                return

    def drop(self, stream):
        with self.room:
            s = self.streams.pop(stream, None)
            self.room.notify_all()
        if s:
            s.gone = True
            s.body.put((b"", 0, True))
            if s.inside and s.inside.sock:
                try:
                    s.inside.sock.shutdown(socket.SHUT_RDWR)
                except OSError:
                    pass

    def start(self, stream, fields, ended):
        # Trailers of a stream that runs are its end and nothing more.
        if stream in self.streams:
            self.streams[stream].over = True
            self.streams[stream].body.put((b"", 0, True))
            return
        if not stream % 2 or stream <= self.last:
            raise ValueError("a stream out of order")
        self.last = stream
        if len(self.streams) >= MOST_STREAMS:
            return self.send(RESET, 0, stream, struct.pack(">I", 7))
        s = Stream(self.first_window)
        s.over = ended
        with self.room:
            self.streams[stream] = s
        threading.Thread(target=self.answer, args=(stream, s, fields, ended), daemon=True).start()

    def answer(self, stream, s, fields, ended):
        try:
            self.pass_on(stream, s, fields, ended)
        except (OSError, ValueError, http.client.HTTPException):
            if not s.gone:
                try:
                    self.send(RESET, 0, stream, struct.pack(">I", 2))
                except (OSError, ssl.SSLError):
                    pass
        finally:
            if s.inside:
                s.inside.close()
            with self.room:
                self.streams.pop(stream, None)

    def pass_on(self, stream, s, fields, ended):
        pseudo = {n: v for n, v in fields if n.startswith(":")}
        plain = [(n, v) for n, v in fields if not n.startswith(":")]
        for n, v in plain:
            # Nothing here may become a line of its own in the request that follows.
            if not n or n != n.lower() or any(c in n for c in " :\r\n\0") or any(c in v for c in "\r\n\0"):
                raise ValueError("a header that cannot be passed on")
        method, path = pseudo.get(":method", ""), pseudo.get(":path", "")
        host = pseudo.get(":authority") or dict(plain).get("host", "")
        if not method.isalpha() or not path.startswith("/") or any(c <= " " for c in path + host):
            raise ValueError("not a request")
        length = dict(plain).get("content-length")
        s.inside = http.client.HTTPConnection("127.0.0.1", self.to, timeout=600)
        s.inside.putrequest(method, path, skip_host=True, skip_accept_encoding=True)
        s.inside.putheader("host", host)
        # Cookies come apart in HTTP/2 and go together again here.
        cookie = "; ".join(v for n, v in plain if n == "cookie")
        for n, v in plain:
            if n not in HOP and n != "cookie":
                s.inside.putheader(n, v)
        if cookie:
            s.inside.putheader("cookie", cookie)
        chunked = not ended and length is None
        if chunked:
            s.inside.putheader("transfer-encoding", "chunked")
        s.inside.endheaders()
        left = None if length is None else int(length)
        sending = True
        while not ended and not s.gone:
            data, counted, ended = s.body.get()
            if left is not None:
                left -= len(data)
                if left < 0 or (ended and left and not s.gone):
                    raise ValueError("not the length it said")
            if sending:
                try:
                    if chunked:
                        if data:
                            s.inside.send(b"%x\r\n%s\r\n" % (len(data), data))
                        if ended:
                            s.inside.send(b"0\r\n\r\n")
                    elif data:
                        s.inside.send(data)
                except OSError:
                    # The server has answered already and reads no more.
                    sending = False
            if counted:
                self.send(WINDOW, 0, 0, struct.pack(">I", counted))
                if not ended:
                    self.send(WINDOW, 0, stream, struct.pack(">I", counted))
        if s.gone:
            return
        answer = s.inside.getresponse()
        head = [(":status", str(answer.status))]
        head += [(n.lower(), v) for n, v in answer.getheaders() if n.lower() not in HOP - {"host"}]
        block = block_of(head)
        parts = [block[i : i + FRAME] for i in range(0, len(block), FRAME)]
        for i, part in enumerate(parts):
            last = END_HEADERS if i == len(parts) - 1 else 0
            self.send(HEADERS if not i else CONTINUATION, last, stream, part)
        while True:
            data = answer.read1(65536)
            if not data:
                break
            while data:
                with self.room:
                    while not s.gone and min(self.window, s.window) <= 0:
                        if not self.room.wait(600):
                            raise OSError("the other side takes nothing")
                    if s.gone:
                        return
                    n = min(len(data), self.window, s.window, self.frame)
                    self.window -= n
                    s.window -= n
                self.send(DATA, 0, stream, data[:n])
                data = data[n:]
        # An answer that broke off must not look like a whole one.
        if answer.length:
            raise OSError("the answer broke off")
        self.send(DATA, END_STREAM, stream)

    def close(self):
        for stream in list(self.streams):
            self.drop(stream)


def one(two, to):
    """HTTP/1.1 after the handshake: the bytes go to the server and back."""
    inside = quick(socket.create_connection(("127.0.0.1", to)))

    def back():
        try:
            while True:
                data = inside.recv(65536)
                if not data:
                    break
                with two.lock:
                    two.tls.write(data)
                two.flush()
            two.sock.shutdown(socket.SHUT_RDWR)
        except (OSError, ssl.SSLError):
            pass

    threading.Thread(target=back, daemon=True).start()
    try:
        while True:
            if not two.held:
                two.more()
            data, two.held = two.held, b""
            inside.sendall(data)
    finally:
        try:
            inside.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass
        inside.close()


def to_proxy(conn):
    """Reaches an egress proxy over TLS. The first line says which: its address,
    port, the name its certificate must have, and in base64 the authorities that
    stand for the system's, or "-". "1" says that it is reached."""
    line = b""
    while not line.endswith(b"\n"):
        one = conn.recv(1)
        if not one or len(line) > 16384:
            return
        line += one
    ip, port, name, authorities = line.decode().split()
    own = None if authorities == "-" else base64.b64decode(authorities).decode()
    context = ssl.create_default_context(cadata=own)
    with quick(socket.create_connection((ip, int(port)), timeout=30)) as plain:
        with context.wrap_socket(plain, server_hostname=name) as outside:
            outside.settimeout(None)
            conn.settimeout(None)
            conn.sendall(b"1")
            tunnel(conn, outside)


def serve(door, work, alive):
    """Gives every connection a thread, for as long as `alive` says so."""
    door.settimeout(1)
    while alive():
        try:
            conn, _ = door.accept()
        except socket.timeout:
            continue
        conn.settimeout(120)
        if conn.family != socket.AF_UNIX:
            quick(conn)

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
        lib = hpack()
        if not lib:
            print("microvm tls: no libnghttp2, so no HTTP/2", file=sys.stderr)
        context.set_alpn_protocols(["h2", "http/1.1"] if lib else ["http/1.1"])
        door = socket.create_server((ip, int(port)))
        server = os.getppid()

        def through(conn):
            two = Two(conn, context, int(to), lib) if lib else None
            if two:
                # The protocol is chosen in the handshake, which is done in memory.
                try:
                    two.handshake()
                    if two.tls.selected_alpn_protocol() == "h2":
                        two.run()
                    else:
                        one(two, int(to))
                except EOFError:
                    pass
                finally:
                    two.close()
                return
            with context.wrap_socket(conn, server_side=True) as outside:
                inside = quick(socket.create_connection(("127.0.0.1", int(to))))
                tunnel(inside, outside)

        return serve(door, through, lambda: os.getppid() == server)

    # "proxy" reaches an egress proxy over TLS and takes the folder alone.
    me, name = ("", "") if mode == "proxy" else (sys.argv[3], sys.argv[4])
    socket_name = {"mitm": "tls.sock", "proxy": "proxy.sock"}.get(mode)
    at = os.path.join(folder, socket_name or f"tls-{sys.argv[5]}.sock")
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

    if mode == "proxy":
        serve(door, to_proxy, alive)
    elif mode == "mitm":
        serve(door, lambda c: answer_as(c, folder, me, name), alive)
    else:
        serve(door, lambda c: join(c, me, name, sys.argv[5]), alive)


if __name__ == "__main__":
    main()
