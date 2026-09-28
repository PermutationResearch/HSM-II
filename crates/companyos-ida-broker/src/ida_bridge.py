"""Small read-only IDAPython endpoint for the optional Company OS IDA broker.

IDA opens the database from its command line before running this script. The
broker owns this process and never accepts arbitrary Python over the socket.
"""

import json
import os
import socket
import time

import ida_auto
import idc


MAX_LINE = 1024 * 1024
IDLE_SECONDS = 180
sock_path = os.environ["COMPANYOS_IDA_BRIDGE_SOCKET"]
ida_auto.auto_wait()
server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
server.bind(sock_path)
os.chmod(sock_path, 0o600)
server.listen(8)
server.settimeout(1)
last_request = time.monotonic()

try:
    while True:
        if time.monotonic() - last_request > IDLE_SECONDS:
            break
        try:
            conn, _ = server.accept()
        except socket.timeout:
            continue
        with conn:
            conn.settimeout(5)
            line = b""
            while not line.endswith(b"\n") and len(line) <= MAX_LINE:
                chunk = conn.recv(min(4096, MAX_LINE + 1 - len(line)))
                if not chunk:
                    break
                line += chunk
            try:
                if not line.endswith(b"\n") or len(line) > MAX_LINE:
                    raise ValueError("invalid_frame")
                request = json.loads(line)
                if request.get("v") != 1 or not isinstance(request.get("id"), str):
                    raise ValueError("invalid_request")
                method = request.get("method")
                if method == "info":
                    result = {"database_path": idc.get_idb_path(), "input_path": idc.get_input_file_path()}
                elif method == "quit":
                    result = {"closing": True}
                else:
                    raise ValueError("unsupported_method")
                response = {"v": 1, "id": request["id"], "ok": True, "result": result}
                last_request = time.monotonic()
            except (ValueError, UnicodeError, json.JSONDecodeError) as error:
                response = {"v": 1, "id": None, "ok": False, "error": str(error)}
                method = None
            conn.sendall((json.dumps(response, separators=(",", ":")) + "\n").encode())
            if method == "quit":
                break
finally:
    server.close()
    try:
        os.unlink(sock_path)
    except OSError:
        pass
    idc.qexit(0)
