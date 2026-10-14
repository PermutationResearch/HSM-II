#!/usr/bin/env python3
"""Framework gate: cached actual build followed by proven fixture binary copy."""
from pathlib import Path
import signal
import subprocess
import sys

ROOT = Path('/Users/cno/.company-os-desktop/integration/zeron-admission-ui-01a13466-C5/checkout')
OWNED = Path('/private/tmp/zeron-candidate-api-acceptance-01a13466/C9-scaffolding')
assert Path.cwd() == ROOT
current = None
cancelled = False
def cancel(number, frame):
    global cancelled
    cancelled = True
    if current is not None and current.poll() is None:
        current.send_signal(signal.SIGTERM)
signal.signal(signal.SIGTERM, cancel)
signal.signal(signal.SIGINT, cancel)
# Forward outer cancellation and wait for the driver, which owns its Cargo
# group. The eight-minute driver bound leaves cleanup time inside ten minutes.
for argv in [
    [sys.executable, '/private/tmp/zeron-candidate-api-acceptance-01a13466/C9-scaffolding/build-driver.py', '--cached'],
    [sys.executable, str(OWNED / 'copy-api-binary.py'), 'cached'],
]:
    if cancelled:
        raise SystemExit(130)
    current = subprocess.Popen(argv)
    try:
        code = current.wait()
    finally:
        if current.poll() is None:
            current.terminate()
            current.wait()
    if code or cancelled:
        raise SystemExit(code or 130)
