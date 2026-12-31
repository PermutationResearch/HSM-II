"""Build a launcher for a specific, already installed OMP privacy guard."""
import ast
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
# Known relay protocol, environment flags and launcher layout. A guard
# update needs review before the native bootstrap can be used with it.
GUARD = "d90bf0f692512cf458488195182ac3be1aa7d5fe862b2df472e0520296df8cfd"


def build(guard, output):
    data = guard.read_bytes()
    digest = hashlib.sha256(data).hexdigest()
    if digest not in (GUARD, "bffae675475782037d4dbf44692267853a2a016f3a11599c719ac6d00b1b550a"):
        raise SystemExit("Unknown guard version. Keep the original launcher.")
    policy = next(node.value for node in ast.walk(ast.parse(data))
                  if isinstance(node, ast.Assign) and isinstance(node.targets[0], ast.Name)
                  and node.targets[0].id == "policy")
    prefix, marker, *_ = policy.values
    if not isinstance(marker, ast.FormattedValue) or marker.value.id != "tag":
        raise SystemExit("Unexpected guard marker")
    # Use the original network policy verbatim with a Seatbelt path parameter.
    # Both known releases use the same network policy. The current
    # transport identifies the session with an additional member file.
    profile = prefix.value.removesuffix('"') + '(param "TAG")) (literal (param "MEMBER")))'

    source = (HERE.parent / "confine.blood").read_text()
    fixed = source.split('let fixed: str = r#"', 1)[1].split('"#', 1)[0]
    if not fixed.startswith("(version 1)") or "(deny file-write*)" not in fixed:
        raise SystemExit("Missing Blood command policy")
    output.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory() as temp:
        header = Path(temp) / "policy.h"
        header.write_text(f'#define PROFILE {json.dumps(profile)}\n#define GUARD_HASH "{digest}"\n')
        subprocess.run(["/usr/bin/clang", "-O2", "-Wall", "-Wextra", "-Werror",
                        "-I", temp, str(HERE / "launch.c"), "-o", str(output / "launch")],
                       check=True)
    (output / "shop.py").write_bytes((HERE / "shop.py").read_bytes())
    (output / "shop.sb").write_text(fixed)


if __name__ == "__main__":
    build(Path(sys.argv[1]), Path(sys.argv[2]))
