"""Give the amd64-emulated APEX world more time to warm its MCP gateway.

The benchmark image hard-codes a five-minute readiness window.  On Colima's
QEMU path, the nine stdio MCP servers can take longer than that to install and
answer their first ``tools/list`` request.  This hook is mounted only into a
single diagnostic/evaluation world container; it leaves the agent container
and the repository runtime untouched.
"""

import sys


if sys.argv and sys.argv[0] == "-m":
    try:
        from runner.gateway import gateway as _gateway

        _gateway.warm_and_check_gateway.__defaults__ = (1400.0, 1.0)
        _gateway.warm_and_check_servers.__defaults__ = (1400.0, 1.0)
        print("world-timeout-sitecustomize: MCP warm-up timeout set to 1400s", file=sys.stderr)
    except Exception as exc:  # pragma: no cover - diagnostic hook in an image
        print(f"world-timeout-sitecustomize: patch failed: {exc!r}", file=sys.stderr)
