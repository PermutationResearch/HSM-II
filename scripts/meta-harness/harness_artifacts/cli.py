"""Bound one local CLI invocation and retain a redacted outcome beside its artifacts."""

from __future__ import annotations

import json
import os
import signal
import sys
import time
import uuid
from collections.abc import Callable
from datetime import datetime, timezone
from pathlib import Path
from types import FrameType

SCHEMA = "hsm.company_os.harness_artifact_receipt.v1"
TIMEOUT_SECONDS = 300
DEFAULT_DIR = Path(__file__).resolve().parents[3] / "runs" / "harness-receipts"


class DeadlineExpired(BaseException):
    """Escape the artifact parsers' ordinary Exception handlers."""


def _expire(_signal: int, _frame: FrameType | None) -> None:
    raise DeadlineExpired


def run(path: str, main: Callable[[], int]) -> int:
    directory = Path(os.environ.get("HSM_HARNESS_RECEIPT_DIR") or DEFAULT_DIR)
    directory.mkdir(mode=0o700, parents=True, exist_ok=True)
    execution_id = str(uuid.uuid4())
    receipt = directory / f"{execution_id}.json"
    started_at = datetime.now(timezone.utc).isoformat()
    start = time.monotonic()
    status = 1
    previous = signal.signal(signal.SIGALRM, _expire)
    try:
        signal.alarm(TIMEOUT_SECONDS)
        status = main()
    except SystemExit as exc:
        # argparse exits for both --help and invalid arguments.
        status = exc.code if isinstance(exc.code, int) else int(exc.code is not None)
        raise
    except DeadlineExpired:
        status = 124
        print(f"{Path(path).name} exceeded {TIMEOUT_SECONDS}s", file=sys.stderr)
    finally:
        signal.alarm(0)
        signal.signal(signal.SIGALRM, previous)
        record = {
            "schema": SCHEMA,
            "execution_id": execution_id,
            "command": Path(path).name,
            "started_at": started_at,
            "duration_ms": int((time.monotonic() - start) * 1000),
            "exit_status": status,
            "outcome": "timeout" if status == 124 else "failed" if status else "succeeded",
        }
        with receipt.open("x", encoding="utf-8") as stream:
            json.dump(record, stream, sort_keys=True)
            stream.write("\n")
    return status
