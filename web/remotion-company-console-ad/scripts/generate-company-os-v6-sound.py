#!/usr/bin/env python3
"""Original sound design for V6: short UI effects plus a soft music bed.

Writes to public/company-os-v6/: whoosh.wav, click.wav, pop.wav, chime.wav,
swarm.wav, and bed.wav (sized to the V6 timeline length given as argv[1]
seconds). The effects are placed on UI events inside the composition; the bed
sits under the voiceover. Placeholder material: replace any file to upgrade.
"""

from __future__ import annotations

import importlib.util
import sys
from pathlib import Path

import numpy as np
import soundfile as sf

spec = importlib.util.spec_from_file_location("v4", Path(__file__).with_name("generate-company-os-v4-music.py"))
v4 = importlib.util.module_from_spec(spec)
spec.loader.exec_module(v4)  # type: ignore[union-attr]

SR = v4.SR
rng = np.random.default_rng(23)
OUT = Path("public/company-os-v6")


def write(name: str, x: np.ndarray, peak: float = 0.8) -> None:
    x = x / (np.max(np.abs(x)) + 1e-9) * peak
    sf.write(OUT / name, np.stack([x, x], axis=1).astype(np.float32), SR, subtype="PCM_16")


def whoosh() -> np.ndarray:
    n = int(0.55 * SR)
    t = np.arange(n) / SR
    noise = rng.standard_normal(n)
    out = np.zeros(n)
    for i in range(12):
        a, b = i * n // 12, (i + 1) * n // 12
        centre = 400 + 3800 * np.sin(np.pi * (i + 0.5) / 12)
        out[a:b] = v4.fft_filter(noise[a:b], low=centre * 0.5, high=centre * 1.6)
    return out * np.sin(np.pi * t / t[-1]) ** 2


def click() -> np.ndarray:
    t = np.arange(int(0.06 * SR)) / SR
    return (np.sin(2 * np.pi * 2400 * t) * 0.6 + v4.fft_filter(rng.standard_normal(t.size), low=3000) * 0.4) * np.exp(-t * 90)


def pop() -> np.ndarray:
    t = np.arange(int(0.18 * SR)) / SR
    freq = 520 + 380 * np.exp(-t * 40)
    return np.sin(2 * np.pi * np.cumsum(freq) / SR) * np.exp(-t * 22)


def chime() -> np.ndarray:
    t = np.arange(int(1.6 * SR)) / SR
    tone = sum(np.sin(2 * np.pi * v4.note(n) * t) * g for n, g in (("E5", 1.0), ("B5", 0.6), ("E6", 0.35)))
    return tone * np.exp(-t * 3.0) * np.minimum(1, t / 0.005)


def swarm() -> np.ndarray:
    n = int(1.4 * SR)
    t = np.arange(n) / SR
    out = np.zeros(n)
    for _ in range(90):
        at = rng.uniform(0, 1.2)
        tick = v4.fft_filter(rng.standard_normal(int(0.02 * SR)), low=2500) * np.exp(-np.arange(int(0.02 * SR)) / SR * 200)
        v4.place(out, tick, at, rng.uniform(0.2, 0.8))
    return out * np.minimum(1, t / 0.3) * np.minimum(1, (t[-1] - t) / 0.3)


def bed(seconds: float) -> np.ndarray:
    n = int(seconds * SR)
    track = np.zeros(n)
    beat = 60 / 96
    progression = ["Am", "F", "C", "G"]
    bar = 4 * beat
    for i in range(int(seconds / bar) + 1):
        chord = progression[i % 4]
        t = np.arange(int((bar + 1.0) * SR)) / SR
        env = np.minimum(1, t / 0.6) * np.minimum(1, np.maximum(0, (bar + 1.0 - t) / 1.0))
        voice = sum(v4.saw(v4.note(name), bar + 1.0)[: t.size] for name in v4.CHORDS[chord][:4])
        v4.place(track, voice * env, i * bar, 0.25)
        for step, name in enumerate(v4.CHORDS[chord][1:5]):
            v4.place(track, v4.pluck(v4.note(name) * 2), i * bar + step * beat, 0.35)
        v4.place(track, v4.bass(v4.note(v4.ROOTS[chord])) * 0.9, i * bar, 0.5)
    track = v4.fft_filter(track, high=2600)
    fade = np.ones(n)
    fade[: int(1.5 * SR)] = np.linspace(0, 1, int(1.5 * SR))
    fade[-int(2.0 * SR):] = np.linspace(1, 0, int(2.0 * SR))
    return track * fade


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    seconds = float(sys.argv[1])
    write("whoosh.wav", whoosh(), 0.7)
    write("click.wav", click(), 0.6)
    write("pop.wav", pop(), 0.6)
    write("chime.wav", chime(), 0.6)
    write("swarm.wav", swarm(), 0.6)
    write("bed.wav", bed(seconds), 0.7)
    print(f"sound design written to {OUT} · bed {seconds:.2f}s")


if __name__ == "__main__":
    main()
