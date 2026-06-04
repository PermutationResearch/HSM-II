"""Preflight for Company OS meta-harness when using local Ollama."""
from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path


def preflight_ollama(repo_root: Path) -> None:
    provider = os.environ.get("HSM_AGENT_CHAT_PROVIDER", "ollama").strip().lower()
    if provider != "ollama":
        return
    script = repo_root / "scripts" / "ollama-prewarm.sh"
    if not script.is_file():
        print(f"warn: missing {script}; skipping Ollama prewarm", file=sys.stderr)
        return
    print("[preflight] Ollama chat prewarm…")
    proc = subprocess.run(["bash", str(script)], cwd=str(repo_root))
    if proc.returncode != 0:
        print(
            "error: Ollama prewarm failed — common cause: qwen3-embedding loaded alongside "
            "the chat model (GPU starved). Run: ollama stop qwen3-embedding:0.6b && "
            "bash scripts/ollama-prewarm.sh. Then restart "
            "bash scripts/company-os-up.sh so Next + hsm_console inherit config/qwen3-ollama.env",
            file=sys.stderr,
        )
        sys.exit(proc.returncode)
