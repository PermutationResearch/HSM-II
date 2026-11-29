#!/usr/bin/env python3
"""Authoritative, scripted DNS for the disposable lab; no recursive forwarding."""
import ipaddress
import socket
import socketserver
import struct
import threading

PUBLIC = "198.18.241.2"  # Benchmark address, reachable only inside the lab.
PRIVATE = "10.241.0.2"
PRIVATE_V6 = "fd43:241::2"
SUFFIX = ".example.test"
NAMES = {name + SUFFIX for name in (
    "allowed", "denied", "private", "mixed-public-first", "mixed-private-first",
    "mixed-family", "rebind-race", "rebind-expiry", "dns-control-before", "dns-control-after")}


def question(packet, response=False):
    if len(packet) < 12:
        raise ValueError("short DNS header")
    identifier, flags, count, _, _, _ = struct.unpack("!6H", packet[:12])
    if count != 1 or flags & 0x7800 or bool(flags & 0x8000) != response:
        raise ValueError("expected one ordinary DNS question")
    offset, labels = 12, []
    while True:
        if offset >= len(packet):
            raise ValueError("truncated question")
        size = packet[offset]
        offset += 1
        if size == 0:
            break
        if size > 63 or offset + size > len(packet):
            raise ValueError("unsupported question label")
        labels.append(packet[offset:offset + size].decode("ascii").lower())
        offset += size
    if offset + 4 > len(packet):
        raise ValueError("truncated question type")
    kind, dns_class = struct.unpack("!HH", packet[offset:offset + 4])
    if dns_class != 1:
        raise ValueError("expected IN class")
    return identifier, flags, ".".join(labels), kind, offset + 4


def receive(stream, length):
    packet = b""
    while len(packet) < length:
        chunk = stream.recv(length - len(packet))
        if not chunk:
            raise ValueError("truncated TCP DNS frame")
        packet += chunk
    return packet


class Script:
    def __init__(self):
        self.lock = threading.Lock()
        self.counts = {}
        self.rebound = False
        self.events = []

    def expire_to_private(self):
        with self.lock:
            self.rebound = True

    def snapshot(self):
        with self.lock:
            return list(self.events)

    def respond(self, packet):
        identifier, flags, name, kind, end = question(packet)
        with self.lock:
            index = self.counts.get((name, kind), 0) + 1
            self.counts[(name, kind)] = index
            answers = []
            if kind == 1 and name in NAMES:
                answers = [PUBLIC]
                if name == "private" + SUFFIX:
                    answers = [PRIVATE]
                elif name == "mixed-public-first" + SUFFIX:
                    answers = [PUBLIC, PRIVATE]
                elif name == "mixed-private-first" + SUFFIX:
                    answers = [PRIVATE, PUBLIC]
                elif name == "rebind-race" + SUFFIX and index > 1:
                    answers = [PRIVATE]
                elif name == "rebind-expiry" + SUFFIX and self.rebound:
                    answers = [PRIVATE]
            elif kind == 28 and name == "mixed-family" + SUFFIX:
                answers = [PRIVATE_V6]
            self.events.append({"name": name, "type": kind, "query_index": index, "answers": answers})
        rcode = 0 if name in NAMES else 3
        header = struct.pack("!6H", identifier, 0x8400 | (flags & 0x0100) | rcode, 1, len(answers), 0, 0)
        records = b""
        for address in answers:
            packed = ipaddress.ip_address(address).packed
            records += b"\xc0\x0c" + struct.pack("!HHIH", kind, 1, 1, len(packed)) + packed
        return header + packet[12:end] + records


class Fixture:
    """Own and join both UDP and TCP DNS servers. Port 0 supports local tests."""
    def __init__(self, host="127.0.0.1", port=0):
        self.script = Script()
        script = self.script

        class UDP(socketserver.BaseRequestHandler):
            def handle(self):
                packet, stream = self.request
                try:
                    stream.sendto(script.respond(packet), self.client_address)
                except (ValueError, UnicodeError):
                    pass  # Malformed fixture requests cannot fabricate successful DNS answers.

        class TCP(socketserver.BaseRequestHandler):
            def handle(self):
                self.request.settimeout(2)
                try:
                    header = receive(self.request, 2)
                    length = struct.unpack("!H", header)[0]
                    if length > 4096:
                        return
                    packet = receive(self.request, length)
                    response = script.respond(packet)
                    self.request.sendall(struct.pack("!H", len(response)) + response)
                except (OSError, ValueError, UnicodeError):
                    pass

        self.udp = socketserver.UDPServer((host, port), UDP)
        self.address = self.udp.server_address
        try:
            self.tcp = socketserver.ThreadingTCPServer(self.address, TCP)
        except BaseException:
            self.udp.server_close()
            raise
        self.threads = []

    def __enter__(self):
        for server in (self.udp, self.tcp):
            thread = threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.02})
            thread.start()
            self.threads.append(thread)
        return self

    def __exit__(self, *_):
        for server in (self.udp, self.tcp):
            server.shutdown()
            server.server_close()
        for thread in self.threads:
            thread.join()


def query(address, name, kind=1, tcp=False):
    """Small wire client for fixture tests; never consults system DNS."""
    identifier = 0x4821
    labels = b"".join(bytes([len(part)]) + part.encode("ascii") for part in name.split(".")) + b"\0"
    packet = struct.pack("!6H", identifier, 0x0100, 1, 0, 0, 0) + labels + struct.pack("!HH", kind, 1)
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM if tcp else socket.SOCK_DGRAM) as stream:
        stream.settimeout(2)
        if tcp:
            stream.connect(address)
            stream.sendall(struct.pack("!H", len(packet)) + packet)
            header = receive(stream, 2)
            length = struct.unpack("!H", header)[0]
            response = receive(stream, length)
        else:
            stream.sendto(packet, address)
            response, source = stream.recvfrom(4096)
            if source != address:
                raise ValueError("unexpected DNS peer")
    if struct.unpack("!H", response[:2])[0] != identifier:
        raise ValueError("unexpected DNS transaction")
    _, _, _, _, offset = question(response, response=True)
    answers = []
    for _ in range(struct.unpack("!H", response[6:8])[0]):
        if response[offset:offset + 2] != b"\xc0\x0c":
            raise ValueError("unexpected fixture answer")
        record_kind, dns_class, ttl, size = struct.unpack("!HHIH", response[offset + 2:offset + 12])
        data = response[offset + 12:offset + 12 + size]
        if record_kind != kind or dns_class != 1 or len(data) != size:
            raise ValueError("unexpected fixture record")
        answers.append({"address": str(ipaddress.ip_address(data)), "ttl": ttl})
        offset += 12 + size
    return answers
