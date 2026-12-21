"""Live authenticated TLS tunnel with bounded keepalive and EOF observations."""
import base64
import http.client
import socket
import ssl
import time


def open_tunnel(port, credential):
    stream = socket.create_connection(('127.0.0.1', port), timeout=5)
    try:
        auth = base64.b64encode(credential.encode()).decode()
        stream.sendall(('CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n'
                        f'Proxy-Authorization: Basic {auth}\r\n\r\n').encode())
        headers = b''
        while b'\r\n\r\n' not in headers and len(headers) < 16384:
            chunk = stream.recv(1)
            if not chunk:
                raise ValueError('truncated CONNECT')
            headers += chunk
        status = int(headers.split(b' ')[1])
        if status != 200:
            stream.close()
            return None, status
        return ssl.create_default_context().wrap_socket(stream, server_hostname='example.com'), status
    except BaseException:
        stream.close()
        raise


def heartbeat(tunnel):
    tunnel.sendall(b'GET / HTTP/1.1\r\nHost: example.com\r\nConnection: keep-alive\r\n\r\n')
    response = http.client.HTTPResponse(tunnel)
    response.begin()
    body = response.read(65536)
    complete = response.isclosed()  # Chunked bodies have length=None even when fully read.
    result = response.status == 200 and bool(body) and complete and not response.will_close
    response.close()
    return result


def await_closed(tunnel, timeout=10):
    deadline = time.monotonic() + timeout
    tunnel.settimeout(0.2)
    while time.monotonic() < deadline:
        try:
            if tunnel.recv(1) == b'':
                return True
            return False  # Unexpected application bytes are not closure evidence.
        except (ssl.SSLEOFError, ConnectionResetError, BrokenPipeError):
            return True
        except (TimeoutError, socket.timeout):
            pass
    return False
