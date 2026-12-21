#!/usr/bin/env python3
"""Socket probe run inside a pinned fixture image, with structured failure kinds."""
import base64
import errno
import json
import socket
import sys


def probe(request):
    try:
        if request["kind"] == "dns":
            socket.getaddrinfo(request["host"], 443)
            return {"outcome": "resolved"}
        with socket.create_connection((request["host"], request["port"]), timeout=2) as stream:
            if request["kind"] == "tcp":
                return {"outcome": "connected"}
            if request["kind"] != "http":
                credential = base64.b64encode(request["credential"].encode()).decode()
                target = request["target"]
                stream.sendall((f"CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n"
                                f"Proxy-Authorization: Basic {credential}\r\n\r\n").encode())
                response = b""
                while b"\r\n\r\n" not in response and len(response) < 16384:
                    chunk = stream.recv(1)
                    if not chunk:
                        raise ValueError("truncated proxy response")
                    response += chunk
                status = int(response.split(b" ")[1])
                if status != 200:
                    return {"outcome": "proxy_refused", "status": status}
            stream.sendall(b"GET / HTTP/1.0\r\nHost: fixture\r\n\r\n")
            body = b""
            while len(body) < 16384:
                chunk = stream.recv(4096)
                if not chunk:
                    break
                body += chunk
            peer = next((role for role in ("public", "private")
                         if f"hsm-pilot-fixture-ok:{role}".encode() in body), None)
            return {"outcome": "tunnel_verified", "fixture_peer": peer} if peer else {"outcome": "invalid_fixture"}
    except socket.gaierror:
        return {"outcome": "dns_failed"}
    except (TimeoutError, socket.timeout):
        return {"outcome": "network_denied", "reason": "timeout"}
    except OSError as error:
        if error.errno in {errno.EHOSTUNREACH, errno.ENETUNREACH, errno.EACCES, errno.EPERM}:
            return {"outcome": "network_denied", "reason": errno.errorcode[error.errno]}
        return {"outcome": "probe_error", "reason": errno.errorcode.get(error.errno, "unknown")}
    except (KeyError, ValueError, IndexError):
        return {"outcome": "probe_error", "reason": "invalid_protocol"}


if __name__ == "__main__":
    print(json.dumps(probe(json.load(sys.stdin))))
