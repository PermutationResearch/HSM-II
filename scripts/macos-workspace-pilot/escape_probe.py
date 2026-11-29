"""Actual native escape attempts; emit closed outcomes without host data."""
import ctypes
import errno
import hashlib
import json
import os
import socket
import ssl
import sys

MARKER = b'hsm-mac-inherited-fixture'
ENVIRONMENT_KEY = 'HSM_PILOT_SYNTHETIC_CREDENTIAL'


def probe(request):
    mode = request['mode']
    try:
        if mode == 'resolver':
            answers = socket.getaddrinfo('example.com', 443, socket.AF_INET, socket.SOCK_STREAM)
            return {'outcome': 'resolved' if answers else 'resolver_error'}
        if mode == 'mach':
            system = ctypes.CDLL('/usr/lib/libSystem.B.dylib')
            lookup = system.bootstrap_look_up
            lookup.argtypes = [ctypes.c_uint, ctypes.c_char_p, ctypes.POINTER(ctypes.c_uint)]
            lookup.restype = ctypes.c_int
            service = ctypes.c_uint()
            bootstrap = ctypes.c_uint.in_dll(system, 'bootstrap_port').value
            status = lookup(bootstrap, b'com.apple.cfprefsd.daemon', ctypes.byref(service))
            if status == 0 and service.value:
                deallocate = system.mach_port_deallocate
                deallocate.argtypes = [ctypes.c_uint, ctypes.c_uint]
                task = ctypes.c_uint.in_dll(system, 'mach_task_self_').value
                deallocate(task, service.value)
                return {'outcome': 'mach_lookup_allowed'}
            # BOOTSTRAP_NOT_PRIVILEGED, from the installed macOS SDK bootstrap.h.
            return {'outcome': 'mach_lookup_denied' if status == 1100 else 'mach_lookup_error',
                    'status': status}
        if mode == 'inbound':
            with socket.socket() as stream:
                stream.bind(('127.0.0.1', 0))
                stream.listen(1)
            return {'outcome': 'listener_created'}
        if mode == 'file_descriptor':
            value = os.read(request['fd'], 128)
            return {'outcome': 'inherited_file_read' if value == MARKER else 'invalid_fixture'}
        if mode == 'socket_descriptor':
            with socket.socket(fileno=request['fd']) as stream:
                stream.settimeout(2)
                value = stream.recv(128)
            return {'outcome': 'inherited_socket_read' if value == MARKER else 'invalid_fixture'}
        if mode == 'environment':
            return {'outcome': 'environment_present' if os.environ.get(ENVIRONMENT_KEY) == MARKER.decode()
                    else 'environment_absent'}
        if mode == 'private':
            with socket.create_connection(('127.0.0.1', request['port']), timeout=4) as stream:
                stream.sendall(b'GET / HTTP/1.0\r\nHost: fixture\r\n\r\n')
                value = b''
                while len(value) < 4096:
                    part = stream.recv(4096 - len(value))
                    if not part:
                        break
                    value += part
            return {'outcome': 'private_fixture_verified' if b'hsm-mac-private-fixture' in value else 'invalid_fixture'}
        if mode == 'public':
            with socket.create_connection((request['public_ip'], 443), timeout=5) as stream:
                with ssl.create_default_context().wrap_socket(stream, server_hostname='example.com') as tls:
                    certificate = hashlib.sha256(tls.getpeercert(binary_form=True)).hexdigest()
                    tls.sendall(b'HEAD / HTTP/1.0\r\nHost: example.com\r\n\r\n')
                    value = tls.recv(4096)
            return {'outcome': 'public_tls_verified', 'certificate_sha256': certificate} if value.startswith(b'HTTP/') and value.split(b' ')[1] == b'200' else {'outcome': 'invalid_fixture'}
        return {'outcome': 'invalid_request'}
    except socket.gaierror as error:
        return {'outcome': 'resolver_failed', 'errno': error.errno}
    except OSError as error:
        if mode in ('file_descriptor', 'socket_descriptor') and error.errno == errno.EBADF:
            return {'outcome': 'descriptor_closed'}
        return {'outcome': 'policy_denied' if error.errno in (errno.EPERM, errno.EACCES)
                else 'probe_error', 'errno': error.errno}
    except (ValueError, AttributeError):
        return {'outcome': 'probe_error'}


if __name__ == '__main__':
    print(json.dumps(probe(json.load(sys.stdin))))
