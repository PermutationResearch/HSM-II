#!/usr/bin/env python3
"""Create sentence-level Company OS narration segments with local Kokoro-ONNX."""

from __future__ import annotations

import json
import os
import sys
from pathlib import Path

import numpy as np
import soundfile as sf
from kokoro_onnx import Kokoro


def fail(message: str) -> None:
    raise SystemExit(message)


def main() -> None:
    if len(sys.argv) != 4:
        fail("Usage: generate-company-os-explainer-kokoro.py INPUT.json OUTPUT.json SEGMENT_DIR")

    input_path = Path(sys.argv[1])
    output_path = Path(sys.argv[2])
    output_dir = Path(sys.argv[3])
    payload = json.loads(input_path.read_text(encoding="utf-8"))
    model_path = Path(os.environ.get("KOKORO_ONNX_MODEL", ""))
    voices_path = Path(os.environ.get("KOKORO_ONNX_VOICES", ""))
    if not model_path.is_file() or not voices_path.is_file():
        fail(
            "Kokoro model files are missing. Set KOKORO_ONNX_MODEL and "
            "KOKORO_ONNX_VOICES to the official Kokoro-ONNX model and voice files."
        )

    voice = os.environ.get("KOKORO_VOICE", "am_liam")
    speed = float(os.environ.get("KOKORO_SPEED", "1.0"))
    engine = Kokoro(str(model_path), str(voices_path))
    sample_rate = None
    scenes = []
    output_dir.mkdir(parents=True, exist_ok=True)

    for scene_index, scene in enumerate(payload["scenes"]):
        parts: list[np.ndarray] = []
        sentence_timings = []
        cursor = 0
        scene_rate = None
        for sentence_index, sentence in enumerate(scene["sentences"]):
            samples, rate = engine.create(sentence, voice=voice, speed=speed, lang="en-us")
            samples = np.asarray(samples, dtype=np.float32).reshape(-1)
            if samples.size == 0 or rate <= 0:
                fail(f"Kokoro produced an empty segment for {scene['id']} sentence {sentence_index + 1}.")
            if scene_rate is not None and scene_rate != rate:
                fail("Kokoro returned inconsistent sample rates inside one scene.")
            scene_rate = rate
            sample_rate = rate

            start = cursor / rate
            parts.append(samples)
            cursor += samples.size
            end = cursor / rate
            sentence_timings.append({"start": start, "end": end})

            if sentence_index + 1 < len(scene["sentences"]):
                pause = np.zeros(round(rate * 0.28), dtype=np.float32)
                parts.append(pause)
                cursor += pause.size

        audio = np.concatenate(parts) if parts else np.array([], dtype=np.float32)
        scene_path = output_dir / f"scene-{scene_index:02d}.wav"
        sf.write(scene_path, audio, scene_rate, subtype="PCM_16")
        scenes.append(
            {
                "id": scene["id"],
                "audioPath": str(scene_path),
                "sampleRate": scene_rate,
                "narrationSeconds": len(audio) / scene_rate,
                "sentenceTimings": sentence_timings,
            }
        )
        print(f"{scene['id']}: {len(audio) / scene_rate:.2f}s · {voice} · {scene_path}", file=sys.stderr)

    result = {
        "voice": voice,
        "speed": speed,
        "sampleRate": sample_rate,
        "model": model_path.name,
        "scenes": scenes,
    }
    output_path.write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
