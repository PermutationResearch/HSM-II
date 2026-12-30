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
GUARD = "bffae675475782037d4dbf44692267853a2a016f3a11599c719ac6d00b1b550a"


def build(guard, output):
    data = guard.read_bytes()
    if hashlib.sha256(data).hexdigest() != GUARD:
        raise SystemExit("Unknown guard version. Keep the original launcher.")
    policy = next(node.value for node in ast.walk(ast.parse(data))
                  if isinstance(node, ast.Assign) and isinstance(node.targets[0], ast.Name)
                  and node.targets[0].id == "policy")
    markers = [v.value.id for v in policy.values if isinstance(v, ast.FormattedValue)]
    if markers != ["tag", "run"]:
        raise SystemExit("Unexpected guard markers")
    # Use the original network policy verbatim with Seatbelt path parameters.
    text = "".join(v.value if isinstance(v, ast.Constant) else "{" + v.value.id + "}" for v in policy.values)
    profile = text.replace('"{tag}"', '(param "TAG")').replace('"{run}/member"', '(param "MEMBER")')
    if "{" in profile:
        raise SystemExit("Unexpected guard policy")
    source = (HERE.parent / "confine.blood").read_text()
    fixed = source.split('let fixed: str = r#"', 1)[1].split('"#', 1)[0]
    if not fixed.startswith("(version 1)") or "(deny file-write*)" not in fixed:
        raise SystemExit("Missing Blood command policy")
    output.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory() as temp:
        header = Path(temp) / "policy.h"
        header.write_text(f'#define PROFILE {json.dumps(profile)}\n#define GUARD_HASH "{GUARD}"\n')
        subprocess.run(["/usr/bin/clang", "-O2", "-Wall", "-Wextra", "-Werror",
                        "-I", temp, str(HERE / "launch.c"), "-o", str(output / "launch")],
                       check=True)
    (output / "shop.py").write_bytes((HERE / "shop.py").read_bytes())
    (output / "shop.sb").write_text(fixed)


if __name__ == "__main__":
    build(Path(sys.argv[1]), Path(sys.argv[2]))
