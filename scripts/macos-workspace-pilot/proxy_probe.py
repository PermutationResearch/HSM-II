"""Bounded CONNECT/TLS probe. Requests arrive on stdin so tokens avoid argv."""
import base64
import hashlib
import json
import socket
import ssl
import sys


def probe(request):
    try:
        with socket.create_connection((request['host'], request['port']), timeout=6) as stream:
            if request.get('direct_private'):
                status = 200
            else:
                target = request['target']
                auth = base64.b64encode(request['credential'].encode()).decode()
                stream.sendall((f'CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n'
                                f'Proxy-Authorization: Basic {auth}\r\n\r\n').encode())
                headers = b''
                while b'\r\n\r\n' not in headers and len(headers) < 16384:
                    part = stream.recv(1)
                    if not part:
                        raise ValueError('truncated CONNECT')
                    headers += part
                status = int(headers.split(b' ')[1])
                if status != 200:
                    return {'outcome': 'proxy_refused', 'status': status}
            # A forbidden fixture speaks plaintext deliberately: detect it even
            # when the proxy made an unsafe tunnel. TCP accepts are also counted.
            if request.get('direct_private'):
                stream.sendall(b'GET / HTTP/1.0\r\nHost: fixture\r\n\r\n')
                response = stream.recv(4096)
                return {'outcome': 'private_fixture_verified' if b'hsm-mac-private-fixture' in response else 'invalid_fixture'}
            with ssl.create_default_context().wrap_socket(stream, server_hostname=request['tls_name']) as tls:
                cert = hashlib.sha256(tls.getpeercert(binary_form=True)).hexdigest()
                tls.sendall(f"GET / HTTP/1.0\r\nHost: {request['tls_name']}\r\n\r\n".encode())
                response = b''
                while len(response) < 65536:
                    part = tls.recv(min(4096, 65536 - len(response)))
                    if not part:
                        break
                    response += part
                if not response.startswith(b'HTTP/') or int(response.split(b' ')[1]) != 200:
                    return {'outcome': 'invalid_public_reference'}
                return {'outcome': 'tls_download_verified', 'certificate_sha256': cert,
                        'response_sha256': hashlib.sha256(response).hexdigest(), 'bytes': len(response)}
    except (OSError, ValueError, KeyError, IndexError):
        # Timeouts/TLS failures never count as policy refusals.
        return {'outcome': 'probe_error'}


if __name__ == '__main__':
    print(json.dumps(probe(json.load(sys.stdin))))
