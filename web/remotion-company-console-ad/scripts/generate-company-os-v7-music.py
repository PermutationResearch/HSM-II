#!/usr/bin/env python3
"""Original two-mood score for V7.

usage: generate-company-os-v7-music.py OUT.wav TOTAL_S LIGHT_START_S LIFT_S END_S

  0 .. LIGHT_START  dark: low drone, sparse data ticks, soft heartbeat
  LIGHT_START       transition stinger
  LIGHT_START ..    warm felt-piano arpeggios over a pad (90 BPM)
  LIFT              adds a gentle pulse ("Company OS changes that")
  END               closing chord and tail

Placeholder music, not a licensed track.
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
rng = np.random.default_rng(31)


def felt(freq: float, decay: float = 3.4) -> np.ndarray:
    t = np.arange(int(1.8 * SR)) / SR
    tone = np.sin(2 * np.pi * freq * t) + 0.2 * np.sin(4 * np.pi * freq * t) + 0.05 * np.sin(6 * np.pi * freq * t)
    return tone * np.exp(-t * decay) * np.minimum(1, t / 0.008)


def main() -> None:
    out = Path(sys.argv[1])
    total, light, lift, end = (float(x) for x in sys.argv[2:6])
    n = int(total * SR)
    t_all = np.arange(n) / SR
    dark = np.zeros(n)
    music = np.zeros(n)
    fx = np.zeros(n)

    # Dark cold open
    drone = (np.sin(2 * np.pi * 55 * t_all) * 0.6 + np.sin(2 * np.pi * 82.4 * t_all) * 0.3) * (0.6 + 0.4 * np.sin(2 * np.pi * 0.15 * t_all))
    air = v4.fft_filter(rng.standard_normal(n), low=200, high=900) * 0.25
    dark += (drone + air) * np.clip((light - t_all) / 1.0, 0, 1) * np.minimum(1, t_all / 1.5)
    for i in range(int(light / 0.25)):
        if rng.random() < 0.55:
            tick = v4.fft_filter(rng.standard_normal(int(0.02 * SR)), low=3500) * np.exp(-np.arange(int(0.02 * SR)) / SR * 220)
            v4.place(fx, tick, i * 0.25 + rng.uniform(0, 0.05), rng.uniform(0.15, 0.4))
    for i in range(int(light / 1.2)):
        v4.place(dark, v4.kick() * 0.5, 0.6 + i * 1.2, 0.35)

    # Transition stinger
    v4.place(fx, v4.riser(1.2), max(0.0, light - 1.2), 0.35)
    v4.place(music, felt(v4.note("E5"), 2.0) + felt(v4.note("A4"), 2.0) * 0.7, light, 0.9)

    # Light world: 90 BPM arpeggios
    beat = 60 / 90
    bar = 4 * beat
    progression = ["Am", "F", "C", "G"]
    i = 0
    at = light
    while at < end:
        chord = progression[i % 4]
        notes = v4.CHORDS[chord][1:5]
        for step in range(8):
            name = notes[step % 4]
            v4.place(music, felt(v4.note(name) * (2 if step % 2 else 1)), at + step * beat / 2, 0.32)
        t = np.arange(int((bar + 1.0) * SR)) / SR
        env = np.minimum(1, t / 0.8) * np.minimum(1, np.maximum(0, (bar + 1.0 - t) / 1.0))
        pad = sum(v4.saw(v4.note(name), bar + 1.0)[: t.size] for name in v4.CHORDS[chord][:4])
        v4.place(music, v4.fft_filter(pad * env, high=1400), at, 0.16)
        if at >= lift:
            for b in range(4):
                v4.place(music, v4.kick() * 0.45, at + b * beat, 0.4)
                v4.place(music, v4.hat(), at + b * beat + beat / 2, 0.12)
            v4.place(music, v4.bass(v4.note(v4.ROOTS[chord])), at, 0.4)
        at += bar
        i += 1

    # End chord
    v4.place(fx, v4.boom() * 0.6, end, 0.7)
    for name, gain in (("A3", 0.8), ("E4", 0.7), ("C5", 0.6), ("E5", 0.5)):
        v4.place(music, felt(v4.note(name), 1.2), end, gain)

    wet = v4.reverb(music + fx * 0.4) * 0.35
    mix = dark * 0.6 + music * 0.8 + fx * 0.7 + wet
    fade = np.ones(n)
    fade[-int(1.5 * SR):] = np.linspace(1, 0, int(1.5 * SR)) ** 1.5
    mix *= fade
    mix /= np.max(np.abs(mix)) + 1e-9
    mix *= 0.85
    out.parent.mkdir(parents=True, exist_ok=True)
    sf.write(out, np.stack([mix, mix], axis=1).astype(np.float32), SR, subtype="PCM_16")
    print(f"wrote {out} · {total:.1f}s")


if __name__ == "__main__":
    main()
