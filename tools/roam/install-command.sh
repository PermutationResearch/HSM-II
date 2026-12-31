#!/bin/bash
# The managed Agent image is replaceable. Dispatch only "roam" in the stable
# user launcher. Model invocations still pass through that launcher's guard.
set -euo pipefail
python3 - "$1" <<'PY'
import os
from pathlib import Path
import shutil
import sys
import tempfile

launcher = Path.home() / ".local/bin/blood-agent"
if not launcher.exists() or launcher.is_symlink():
    sys.exit("Expected a managed Blood Agent launcher in ~/.local/bin.")
command = '''# Blood Terminal native Roam entry
if [ "${1:-}" = roam ]; then
    shift
    exec "$HOME/Applications/Blood Terminal.app/Contents/MacOS/look" roam "$@"
fi
'''
original = launcher.read_text()
if command in original:
    sys.exit(0)
if not original.startswith("#!/bin/sh\n") or "/omp-blood-privacy/launch blood-agent" not in original:
    sys.exit("Unrecognized launcher. Leaving it unchanged.")
backup = Path(sys.argv[1]) / "blood-agent.previous"
if backup.exists():
    sys.exit("Choose a new backup directory.")
shutil.copy2(launcher, backup)
with tempfile.NamedTemporaryFile("w", dir=launcher.parent, delete=False) as f:
    f.write(original.replace("#!/bin/sh\n", "#!/bin/sh\n" + command, 1))
temp = Path(f.name)
try:
    temp.chmod(launcher.stat().st_mode & 0o777)
    if launcher.read_text() != original:
        sys.exit("Launcher changed during installation.")
    os.replace(temp, launcher)
finally:
    temp.unlink(missing_ok=True)
PY
