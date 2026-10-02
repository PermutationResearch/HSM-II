#!/usr/bin/env python3
"""Original 150 BPM temp score for the V5 cut (28 s, 0.4 s per beat).

Sections follow src/v5/CompanyOSV5.tsx:
  0.0-8.0   Act I   warm felt plucks on every cut, pad, heartbeat sub
  8.0-14.4  Act II  tight pulse: kick every beat, 16th hats, a tick per cut
  14.4-22.4 Act III half-time and open: kick/clap, wide chords, bell per cut
  22.4-24.0 bend    riser
  24.0-28.0 end     boom and a held chord

Placeholder music, not a licensed track: replace public/company-os-v5/music.wav.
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
BEAT = 0.4
TOTAL = 28.0
N = int(SR * TOTAL)
rng = np.random.default_rng(11)
note = v4.note


def place(track: np.ndarray, sound: np.ndarray, at: float, gain: float = 1.0) -> None:
    v4.place(track, sound, at, gain)


def felt(freq: float) -> np.ndarray:
    t = np.arange(int(1.2 * SR)) / SR
    tone = np.sin(2 * np.pi * freq * t) + 0.22 * np.sin(4 * np.pi * freq * t) + 0.06 * np.sin(6 * np.pi * freq * t)
    return tone * np.exp(-t * 4.2) * np.minimum(1, t / 0.006)


def tick() -> np.ndarray:
    t = np.arange(int(0.03 * SR)) / SR
    return v4.fft_filter(rng.standard_normal(t.size), low=4000) * np.exp(-t * 220)


def pad(chords: list[tuple[float, float, str]], level: float) -> tuple[np.ndarray, np.ndarray]:
    left = np.zeros(N)
    right = np.zeros(N)
    for start, length, chord in chords:
        t = np.arange(int((length + 0.6) * SR)) / SR
        env = np.minimum(1, t / 0.25) * np.minimum(1, np.maximum(0, (length + 0.6 - t) / 0.6))
        vl = np.zeros(t.size)
        vr = np.zeros(t.size)
        for name in v4.CHORDS[chord]:
            f = note(name)
            vl += v4.saw(f * 2 ** (-7 / 1200), length + 0.6)[: t.size]
            vr += v4.saw(f * 2 ** (7 / 1200), length + 0.6)[: t.size]
        place(left, vl * env, start, level)
        place(right, vr * env, start, level)
    return v4.fft_filter(left, high=1700), v4.fft_filter(right, high=1700)


def main() -> None:
    out = Path(sys.argv[1] if len(sys.argv) > 1 else "public/company-os-v5/music.wav")
    drums = np.zeros(N)
    low = np.zeros(N)
    keys = np.zeros(N)
    fx = np.zeros(N)

    # Act I: one felt note per cut (18 cuts + 2-beat flatten)
    melody = ["A4", "C5", "E5", "A5", "G5", "E5", "D5", "E5", "C5", "A4", "C5", "D5", "E5", "G5", "A5", "G5", "E5", "D5"]
    for i, name in enumerate(melody):
        place(keys, felt(note(name)), i * BEAT, 0.9)
        if i % 2 == 0:
            place(low, v4.bass(note("A1")) * 0.8, i * BEAT, 0.45)
    place(fx, v4.riser(1.6), 6.4, 0.45)
    pad_a = [(0.0, 3.2, "Am"), (3.2, 3.2, "F"), (6.4, 1.6, "G")]

    # Act II: tight pulse, a tick on every cut
    for i in range(16):
        at = 8.0 + i * BEAT
        place(drums, v4.kick(), at, 0.95)
        for s in range(4):
            place(drums, v4.hat(), at + s * BEAT / 4, 0.22 if s % 2 else 0.12)
        place(fx, tick(), at, 0.9)
        root = ["A1", "A1", "F1", "F1", "C2", "C2", "G1", "G1"][(i // 2) % 8]
        place(low, v4.bass(note(root)), at, 0.6)
        place(low, v4.bass(note(root)), at + BEAT / 2, 0.35)
    place(fx, v4.hit(), 8.0, 0.8)
    place(fx, v4.hit(), 8.0 + 9 * BEAT, 0.7)
    place(fx, v4.riser(1.2), 13.2, 0.4)

    # Act III: half time, bell on each 2-beat cut
    bells = ["E5", "A5", "C6", "B5", "A5", "G5", "E5"]
    for i in range(10):
        bar = 14.4 + i * 4 * BEAT * 0.5
        place(drums, v4.kick(), bar, 0.9)
        place(drums, v4.clap(), bar + 2 * BEAT, 0.55)
        place(drums, v4.hat(), bar + BEAT, 0.18)
        place(drums, v4.hat(), bar + 3 * BEAT, 0.18)
    for i, name in enumerate(bells):
        place(keys, v4.pluck(note(name)), 14.4 + i * 2 * BEAT, 0.6)
    for i in range(20):
        place(low, v4.bass(note(["A1", "F1", "C2", "G1"][(i // 5) % 4])), 14.4 + i * BEAT, 0.4)
    pad_c = [(14.4, 1.6, "Am"), (16.0, 1.6, "F"), (17.6, 1.6, "C"), (19.2, 1.6, "G"), (20.8, 1.6, "Am")]
    place(fx, v4.hit(), 14.4, 0.9)

    # Bend + end
    place(fx, v4.riser(1.6), 22.4, 0.6)
    place(fx, v4.boom(), 24.0, 1.1)
    place(keys, v4.pluck(note("A4")) + v4.pluck(note("E5")) * 0.7 + v4.pluck(note("C5")) * 0.6, 24.0, 0.9)
    pad_end = [(22.4, 1.6, "G"), (24.0, 3.6, "Am")]

    pl, pr = pad(pad_a + pad_c + pad_end, 0.3)
    wet = v4.reverb(keys + fx * 0.3) * 0.4
    mono = drums * 0.9 + low * 0.8 + fx * 0.8 + keys * 0.6 + wet
    left = mono + pl * 0.2
    right = mono + pr * 0.2
    fade = np.ones(N)
    tail = int(1.0 * SR)
    fade[-tail:] = np.linspace(1, 0, tail) ** 1.5
    stereo = np.stack([left * fade, right * fade], axis=1)
    stereo /= np.max(np.abs(stereo)) + 1e-9
    stereo *= 0.89
    out.parent.mkdir(parents=True, exist_ok=True)
    sf.write(out, stereo.astype(np.float32), SR, subtype="PCM_16")
    print(f"wrote {out} · {TOTAL:.1f}s")


if __name__ == "__main__":
    main()
