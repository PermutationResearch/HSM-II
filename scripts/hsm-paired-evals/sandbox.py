"""Run the pinned Node regression against proposed code in a macOS sandbox."""

import json
import re
import subprocess
import sys
from pathlib import Path

from fixtures import ARGV

SANDBOX = Path("/usr/bin/sandbox-exec")


def require_sandbox():
    if sys.platform != "darwin" or not SANDBOX.is_file():
        raise ValueError(
            "Live HSM evals require macOS sandbox-exec for candidate tests."
        )


def check(work, node):
    require_sandbox()
    work = work.resolve()
    node = Path(node).resolve(strict=True)
    temp = work / ".check-temp"
    temp.mkdir(exist_ok=True)
    developer = Path(
        subprocess.check_output(["/usr/bin/xcode-select", "-p"], text=True).strip()
    )
    literals = " ".join(
        f"(literal {json.dumps(str(p))})"
        for p in sorted(set(work.parents) | set(node.parents))
    )

    def path(value):
        return json.dumps(str(value))

    # File and process permissions are limited to the fixture, toolchains and
    # scratch. A deny-by-default profile keeps candidate JavaScript off the network.
    profile = f"""(version 1)
    (deny default)
    (allow process-fork)
    (allow process-exec (literal {path(node)}) (literal "/usr/bin/git") (literal "/bin/sh")
        (literal {path(developer / "usr/bin/git")}))
    (allow sysctl-read)
    (allow mach-lookup)
    (allow file-read-metadata {literals} (literal "/private/etc") (literal "/etc"))
    (allow file-read* (subpath {path(developer)}) (subpath {path(work)}) (subpath {path(node.parent.parent)})
        (subpath "/System") (subpath "/usr/lib") (subpath "/usr/bin") (subpath "/bin")
        (subpath "/opt/homebrew/Cellar") (subpath "/opt/homebrew/lib") (subpath "/dev")
        (literal "/") (literal "/private") (literal "/private/tmp")
        (literal "/private/etc/paths") (literal "/private/etc/gitconfig") (literal "/etc/gitconfig"))
    (allow file-write* (subpath {path(temp)}) (literal "/dev/null"))"""
    env = {
        "PATH": f"{node.parent}:{developer / 'usr/bin'}:/usr/bin:/bin",
        "TMPDIR": str(temp),
        "HOME": str(temp),
        "DEVELOPER_DIR": str(developer),
        "GIT_CONFIG_GLOBAL": "/dev/null",
        "GIT_CONFIG_NOSYSTEM": "1",
        "LANG": "C",
        "LC_ALL": "C",
    }
    try:
        result = subprocess.run(
            [str(SANDBOX), "-p", profile, str(node), *ARGV[1:]],
            cwd=work,
            env=env,
            capture_output=True,
            text=True,
            timeout=40,
            check=False,
        )
    except subprocess.TimeoutExpired:
        return {
            "exit_code": 124,
            "completed": False,
            "tests_executed": 0,
            "output": "Test process timed out.",
        }
    count = re.search(r"^(?:ℹ|#) tests (\d+)", result.stdout, re.MULTILINE)
    return {
        "exit_code": result.returncode,
        "completed": True,
        "tests_executed": int(count[1]) if count else 0,
        "output": (result.stdout + "\n" + result.stderr)[-5000:],
    }
