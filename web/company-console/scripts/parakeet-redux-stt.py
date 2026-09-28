#!/usr/bin/env python3
"""Transcribe one normalized WAV file with Moondream Parakeet Redux via Photon."""

from __future__ import annotations

import json
import os
import sys
from pathlib import Path


def main() -> int:
    if len(sys.argv) != 2:
        raise ValueError("usage: parakeet-redux-stt.py AUDIO.wav")
    audio_path = Path(sys.argv[1]).resolve(strict=True)
    if not audio_path.is_file() or audio_path.stat().st_size == 0:
        raise ValueError("audio input must be a non-empty regular file")

    try:
        import moondream as md
    except ImportError as error:
        raise RuntimeError("Install moondream 2.4 or later in the configured Parakeet Python environment.") from error

    model_id = os.environ.get("HSM_PARKEET_MODEL", "moondream/parakeet-redux").strip()
    device = os.environ.get("HSM_PARKEET_DEVICE", "").strip()
    model = md.photon(model_id, device=device) if device else md.photon(model_id)
    with model as speech:
        result = speech.transcribe(audio=str(audio_path))
    transcript = result.get("text") if isinstance(result, dict) else None
    if not isinstance(transcript, str) or not transcript.strip():
        raise ValueError("Parakeet Redux returned no transcript")
    print(json.dumps({"text": transcript.strip()}, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except Exception as error:
        print(f"Parakeet Redux STT: {error}", file=sys.stderr)
        raise SystemExit(1)
