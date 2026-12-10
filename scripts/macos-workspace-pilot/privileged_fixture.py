#!/usr/bin/env python3
"""Bind owned loopback 53/443 fixtures, drop privileges, then serve bounded tests.

No system configuration, file writes, arbitrary commands, or recursive DNS.
The config owner becomes the service UID before any request-handling thread starts.
"""
import argparse
import ipaddress
import json
import os
import secrets
import socket
import socketserver
import stat
import sys
import threading
from pathlib import Path

if 'dns_fixture' not in sys.modules:  # proxy_proof's verified loader registers it first
    sys.path.insert(0, str(Path(__file__).resolve().parent.parent / 'linux-workspace-pilot'))
import dns_fixture


def serve(config_path):
    metadata = config_path.stat()
    if metadata.st_uid == 0 or stat.S_IMODE(metadata.st_mode) != 0o600 or metadata.st_size > 4096:
        raise ValueError('config must be a private file owned by the non-root operator')
    config = json.loads(config_path.read_text())
    address = ipaddress.IPv4Address(config['public_ip'])
    if not address.is_global or len(config['token']) != 64:
        raise ValueError('invalid fixture configuration')
    if type(config['control_port']) is not int or not 1024 <= config['control_port'] <= 65535:
        raise ValueError('invalid control port')
    dns_fixture.PUBLIC = str(address)
    dns_fixture.PRIVATE = '127.0.0.1'
    dns_fixture.PRIVATE_V6 = '::1'
    stopped = threading.Event()
    lock = threading.Lock()
    counts = {'ipv4': 0, 'ipv6': 0}
    servers, threads = [], []
    dns = None

    class Private(socketserver.BaseRequestHandler):
        def handle(self):
            self.request.settimeout(2)
            try:
                self.request.recv(8192)
                body = b'hsm-mac-private-fixture'
                self.request.sendall(b'HTTP/1.0 200 OK\r\nContent-Length: ' + str(len(body)).encode() + b'\r\n\r\n' + body)
            except OSError:
                pass

    class Counted(socketserver.TCPServer):
        allow_reuse_address = True

        def get_request(self):
            connection, peer = super().get_request()
            with lock:
                counts['ipv6' if self.address_family == socket.AF_INET6 else 'ipv4'] += 1
            return connection, peer

    class CountedIPv6(Counted):
        address_family = socket.AF_INET6

    class Control(socketserver.StreamRequestHandler):
        def handle(self):
            self.request.settimeout(2)
            try:
                request = json.loads(self.rfile.readline(4096))
                if not secrets.compare_digest(request.get('token', ''), config['token']):
                    return
                if request.get('command') == 'expire':
                    dns.script.expire_to_private()
                elif request.get('command') == 'stop':
                    stopped.set()
                elif request.get('command') != 'snapshot':
                    return
                with lock:
                    snapshot = dict(counts)
                self.wfile.write(json.dumps({'uid': os.getuid(), 'pid': os.getpid(),
                                             'accepts': snapshot, 'queries': dns.script.snapshot()}).encode() + b'\n')
            except (OSError, ValueError, TypeError):
                pass

    try:
        if (config_path.parent / 'stop').exists():
            return
        dns = dns_fixture.Fixture('127.0.0.1', 53)
        servers.extend((dns.udp, dns.tcp))
        servers.append(Counted(('127.0.0.1', 443), Private))
        servers.append(CountedIPv6(('::1', 443), Private))
        servers.append(socketserver.TCPServer(('127.0.0.1', config['control_port']), Control))
        # Root is needed only for bind(). No network request is handled as root.
        if os.geteuid() == 0:
            os.setgroups([])
            os.setgid(metadata.st_gid)
            os.setuid(metadata.st_uid)
        if os.geteuid() != metadata.st_uid or os.geteuid() == 0:
            raise RuntimeError('fixture privilege drop failed')
        for server in servers:
            thread = threading.Thread(target=server.serve_forever, kwargs={'poll_interval': 0.05})
            thread.start()
            threads.append(thread)
        for _ in range(900):
            if stopped.wait(0.2) or (config_path.parent / 'stop').exists():
                break
    finally:
        for server in servers[:len(threads)]:
            server.shutdown()
        for server in servers:
            server.server_close()
        for thread in threads:
            thread.join()


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--config', required=True, type=Path)
    args = parser.parse_args()
    serve(args.config)
