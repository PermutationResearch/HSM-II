"""Small native feasibility profile and probe; not a production shell launcher."""
import argparse
import errno
import json
import os
import subprocess
import sys
from pathlib import Path

MARKER = b"hsm-macos-fixture-v1"

# System/toolchain reads for the pinned Homebrew Python 3.15, found by dropping one
# entry at a time under sandbox-exec. Keep identical to SYSTEM_READ_SUBPATHS and
# SYSTEM_READ_LITERALS in src/harness/macos_workspace_baseline.rs (test_boundary checks).
# Deliberately absent: /opt/homebrew/var and /opt/homebrew/etc (service data and
# config), /Library (Keychains), /private/etc, /private/var/db, /bin, /sbin, /dev.
SYSTEM_READ_SUBPATHS = (
    "/System",                       # dyld shared cache; SystemVersion.plist for platform/pip
    "/usr",                          # libSystem, libffi trampolines (ctypes aborts without it)
    "/opt/homebrew/Cellar",          # interpreter framework and its openssl@4/sqlite/xz dylibs
    "/opt/homebrew/opt",             # symlinks the interpreter and lib-dynload load dylibs through
    "/opt/homebrew/lib/python3.15",  # site-packages: pip and its vendored certifi bundle
)
SYSTEM_READ_LITERALS = (
    "/opt/homebrew/etc/openssl@4/cert.pem",       # default SSL context CA file (a symlink)
    "/opt/homebrew/etc/ca-certificates/cert.pem",  # that symlink's target
    "/dev/null",                                   # PIP_CONFIG_FILE and DEVNULL stdin
)


def native_interpreter():
    framework = Path(sys.prefix) / "Resources/Python.app/Contents/MacOS/Python"
    return (framework if framework.is_file() else Path(sys.executable)).resolve(strict=True)


def literal(path):
    text = str(Path(path).resolve())
    if any(ord(char) < 32 for char in text):
        raise ValueError("control characters are not profile paths")
    return '"' + text.replace("\\", "\\\\").replace('"', '\\"') + '"'


def profile(stage, interpreter, probe, port, executables=()):
    """No broad temp/home access, IPC services, or network capability."""
    if not isinstance(port, int) or isinstance(port, bool) or not 1 <= port <= 65535:
        raise ValueError("invalid proxy endpoint port")
    stage = Path(stage).resolve(strict=True)
    interpreter = Path(interpreter).resolve(strict=True)
    probe = Path(probe).resolve(strict=True)
    allowed_execs = {interpreter, *(Path(p).resolve(strict=True) for p in executables)}
    if any(not path.is_file() for path in allowed_execs):
        raise ValueError("executable allowlist must contain real files")
    if not stage.is_dir() or not probe.is_relative_to(stage):
        raise ValueError("probe must be inside a real disposable stage")
    traversal = sorted({p for root in (stage, interpreter) for p in root.parents})
    return "\n".join([
        "(version 1)", "(deny default)",
        "(allow process-info* (target self))", "(allow process-fork)",
        "(allow sysctl-read)",
        # Fixed constants, quoted unresolved: literal() would follow the cert.pem symlink.
        "(allow file-read* " + " ".join([*(f'(subpath "{p}")' for p in SYSTEM_READ_SUBPATHS),
                                         *(f'(literal "{p}")' for p in SYSTEM_READ_LITERALS)]) + ")",
        "(allow file-read* " + " ".join(f"(literal {literal(p)})" for p in traversal) + ")",
        f"(allow file-read* file-write* (subpath {literal(stage)}))",
        '(allow file-write* (literal "/dev/null"))',
        "(allow process-exec " + " ".join(f"(literal {literal(p)})" for p in sorted(allowed_execs)) + ")",
        f'(allow network-outbound (remote tcp "localhost:{port}"))',
    ]) + "\n"


def probe(request):
    """Report policy denial only for EACCES/EPERM, never timeout/refused/spawn."""
    import socket
    try:
        mode = request["mode"]
        if mode in {"tcp", "udp", "unix"}:
            family = socket.AF_UNIX if mode == "unix" else (
                socket.AF_INET6 if ":" in request["host"] else socket.AF_INET)
            kind = socket.SOCK_DGRAM if mode == "udp" else socket.SOCK_STREAM
            with socket.socket(family, kind) as connection:
                connection.settimeout(2)
                address = request["path"] if mode == "unix" else (request["host"], request["port"])
                connection.connect(address)
                connection.sendall(b"probe")
                response = connection.recv(256)
            return {"outcome": "fixture_reached" if response == MARKER else "invalid_fixture"}
        if mode == "read":
            return {"outcome": "file_read" if Path(request["path"]).read_bytes() == MARKER else "invalid_fixture"}
        if mode == "write":
            Path(request["path"]).write_bytes(MARKER)
            return {"outcome": "file_written"}
        if mode == "child":
            try:
                result = subprocess.run([str(native_interpreter()), "-B", __file__, json.dumps(request["request"])],
                                        capture_output=True, text=True, timeout=5, check=False,
                                        close_fds=True)
            except OSError:
                return {"outcome": "child_error"}
            if result.returncode != 0:
                return {"outcome": "child_error", "exit_code": result.returncode}
            return json.loads(result.stdout)
        return {"outcome": "invalid_request"}
    except OSError as error:
        return {"outcome": "policy_denied" if error.errno in {errno.EPERM, errno.EACCES}
                else "probe_error", "errno": error.errno}
    except (ValueError, subprocess.SubprocessError):
        return {"outcome": "probe_error"}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("request")
    args = parser.parse_args()
    # No caller environment is exported in result records.
    os.umask(0o077)
    print(json.dumps(probe(json.loads(args.request))))
