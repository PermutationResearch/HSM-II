#!/usr/bin/env python3
"""Synthesize an original 120 BPM temp track for the V4 launch film.

Bars match src/v4/CompanyOSV4.tsx (2 s per bar, 25 bars):
  0-3  texture montage: pad + a pluck on every cut
  4-5  title card: swell and boom
  6-19 product act: groove (kick, hats, bass, pad), clap from bar 10
  19   breakdown and riser
  20-22 feature hits: impact on every cut
  23-24 end card: boom and a sustained chord

This is a placeholder bed, not a licensed track. Replace the output file with
real music at the same path to keep every cut on the beat.
"""

from __future__ import annotations

import sys
from pathlib import Path

import numpy as np
import soundfile as sf

SR = 48_000
BEAT = 0.5
BAR = 2.0
BARS = 25
N = int(SR * BAR * BARS)
rng = np.random.default_rng(7)


def note(name: str) -> float:
    names = {"C": -9, "C#": -8, "D": -7, "D#": -6, "E": -5, "F": -4, "F#": -3, "G": -2, "G#": -1, "A": 0, "A#": 1, "B": 2}
    pitch, octave = name[:-1], int(name[-1])
    return 440.0 * 2 ** ((names[pitch] + (octave - 4) * 12) / 12)


CHORDS = {
    "Am": ["A3", "C4", "E4", "G4", "B4"],
    "F": ["F3", "A3", "C4", "E4", "G4"],
    "C": ["C4", "E4", "G4", "B4", "D5"],
    "G": ["G3", "B3", "D4", "A4", "D5"],
}
ROOTS = {"Am": "A1", "F": "F1", "C": "C2", "G": "G1"}
PLAN = ["Am", "Am", "F", "F", "C", "G"] + ["Am", "F", "C", "G"] * 3 + ["Am", "F"] + ["Am", "F", "G"] + ["Am", "Am"]
assert len(PLAN) == BARS


def fft_filter(x: np.ndarray, low: float | None = None, high: float | None = None) -> np.ndarray:
    spectrum = np.fft.rfft(x)
    freqs = np.fft.rfftfreq(x.size, 1 / SR)
    gain = np.ones_like(freqs)
    if high is not None:
        gain *= 1 / np.sqrt(1 + (freqs / high) ** 4)
    if low is not None:
        gain *= 1 / np.sqrt(1 + (low / np.maximum(freqs, 1e-3)) ** 4)
    return np.fft.irfft(spectrum * gain, n=x.size)


def place(track: np.ndarray, sound: np.ndarray, at_seconds: float, gain: float = 1.0) -> None:
    start = int(at_seconds * SR)
    end = min(track.size, start + sound.size)
    if start < track.size:
        track[start:end] += sound[: end - start] * gain


def saw(freq: float, seconds: float) -> np.ndarray:
    t = np.arange(int(seconds * SR)) / SR
    return 2 * ((t * freq) % 1.0) - 1


def pad_track() -> tuple[np.ndarray, np.ndarray]:
    left = np.zeros(N)
    right = np.zeros(N)
    length = BAR + 0.8
    t = np.arange(int(length * SR)) / SR
    env = np.minimum(1, t / 0.35) * np.minimum(1, np.maximum(0, (length - t) / 0.8))
    for bar, chord in enumerate(PLAN):
        voice_l = np.zeros(t.size)
        voice_r = np.zeros(t.size)
        for name in CHORDS[chord]:
            f = note(name)
            voice_l += saw(f * 2 ** (-6 / 1200), length) + saw(f * 2 ** (4 / 1200), length)
            voice_r += saw(f * 2 ** (6 / 1200), length) + saw(f * 2 ** (-4 / 1200), length)
        level = 0.55 if bar in (4, 5, 23, 24) else 0.35
        place(left, voice_l * env, bar * BAR, level)
        place(right, voice_r * env, bar * BAR, level)
    return fft_filter(left, high=1500), fft_filter(right, high=1500)


def pluck(freq: float) -> np.ndarray:
    t = np.arange(int(1.4 * SR)) / SR
    tone = np.sin(2 * np.pi * freq * t) + 0.35 * np.sin(4 * np.pi * freq * t) + 0.12 * np.sin(6 * np.pi * freq * t)
    return tone * np.exp(-t * 3.2) * np.minimum(1, t / 0.004)


def kick() -> np.ndarray:
    t = np.arange(int(0.45 * SR)) / SR
    freq = 44 + 90 * np.exp(-t * 32)
    phase = 2 * np.pi * np.cumsum(freq) / SR
    body = np.sin(phase) * np.exp(-t * 8)
    click = rng.standard_normal(t.size) * np.exp(-t * 400) * 0.25
    return np.tanh((body + click) * 1.6)


def hat() -> np.ndarray:
    t = np.arange(int(0.09 * SR)) / SR
    return fft_filter(rng.standard_normal(t.size), low=7000) * np.exp(-t * 55)


def clap() -> np.ndarray:
    t = np.arange(int(0.3 * SR)) / SR
    noise = fft_filter(rng.standard_normal(t.size), low=900, high=3500)
    env = np.zeros(t.size)
    for offset in (0.0, 0.012, 0.024):
        shifted = np.clip(t - offset, 0, None)
        env += (t >= offset) * np.exp(-shifted * 28)
    return noise * env * 0.6


def bass(freq: float) -> np.ndarray:
    t = np.arange(int(0.24 * SR)) / SR
    tone = np.sin(2 * np.pi * freq * t) + 0.3 * np.sin(4 * np.pi * freq * t)
    return np.tanh(tone * np.exp(-t * 7) * 1.4)


def boom() -> np.ndarray:
    t = np.arange(int(2.2 * SR)) / SR
    freq = 38 + 40 * np.exp(-t * 6)
    body = np.sin(2 * np.pi * np.cumsum(freq) / SR) * np.exp(-t * 1.6)
    air = fft_filter(rng.standard_normal(t.size), high=900) * np.exp(-t * 5) * 0.5
    return np.tanh((body + air) * 1.3)


def hit() -> np.ndarray:
    t = np.arange(int(0.8 * SR)) / SR
    noise = fft_filter(rng.standard_normal(t.size), low=200, high=6000) * np.exp(-t * 14)
    thump = np.sin(2 * np.pi * 55 * t) * np.exp(-t * 9)
    return np.tanh((noise * 0.7 + thump) * 1.2)


def riser(seconds: float) -> np.ndarray:
    size = int(seconds * SR)
    noise = rng.standard_normal(size)
    out = np.zeros(size)
    chunks = 16
    for i in range(chunks):
        a, b = i * size // chunks, (i + 1) * size // chunks
        out[a:b] = fft_filter(noise[a:b], low=300, high=500 + 9000 * (i / chunks) ** 2)
    return out * np.linspace(0, 1, size) ** 2


def reverb(x: np.ndarray, seconds: float = 1.6) -> np.ndarray:
    t = np.arange(int(seconds * SR)) / SR
    ir = rng.standard_normal(t.size) * np.exp(-t * 3.5)
    ir = fft_filter(ir, high=5000)
    size = x.size + ir.size
    wet = np.fft.irfft(np.fft.rfft(x, size) * np.fft.rfft(ir, size), n=size)[: x.size]
    return wet / (np.max(np.abs(wet)) + 1e-9)


def main() -> None:
    out_path = Path(sys.argv[1] if len(sys.argv) > 1 else "public/company-os-v4/music.wav")
    pad_l, pad_r = pad_track()
    drums = np.zeros(N)
    low = np.zeros(N)
    fx = np.zeros(N)
    bells = np.zeros(N)

    motif = ["A4", "C5", "E5", "G5", "E5", "D5", "C5", "A4"]
    for index, name in enumerate(motif):
        place(bells, pluck(note(name)), index * 1.0, 0.8)
    place(fx, riser(2.0), 2 * BAR, 0.35)
    place(fx, boom(), 4 * BAR, 1.0)
    place(bells, pluck(note("E5")) + pluck(note("A5")) * 0.6, 4 * BAR, 0.8)

    for bar in range(6, 19):
        chord = PLAN[bar]
        for beat in range(4):
            at = bar * BAR + beat * BEAT
            place(drums, kick(), at, 0.95)
            place(drums, hat(), at + BEAT / 2, 0.28)
            if bar >= 10 and beat in (1, 3):
                place(drums, clap(), at, 0.55)
            for eighth in range(2):
                place(low, bass(note(ROOTS[chord])), at + eighth * BEAT / 2, 0.55 if eighth == 0 else 0.32)
    for bar in (9, 14):
        place(fx, hit(), bar * BAR, 0.8)
    place(fx, riser(BAR), 19 * BAR, 0.5)
    place(bells, pluck(note("A4")), 19 * BAR, 0.6)
    place(bells, pluck(note("E5")), 19 * BAR + 1.0, 0.5)

    for bar in range(20, 23):
        chord = PLAN[bar]
        for beat in range(4):
            at = bar * BAR + beat * BEAT
            place(drums, kick(), at, 1.0)
            place(drums, hat(), at + BEAT / 2, 0.32)
            place(drums, hat(), at + BEAT / 4, 0.14)
            if beat in (1, 3):
                place(drums, clap(), at, 0.6)
            place(low, bass(note(ROOTS[chord])), at, 0.6)
            place(low, bass(note(ROOTS[chord])), at + BEAT / 2, 0.35)
    for index in range(6):
        place(fx, hit(), 20 * BAR + index * 1.0, 0.75)
        place(bells, pluck(note(["A5", "G5", "E5", "D5", "C5", "E5"][index])), 20 * BAR + index * 1.0, 0.45)

    place(fx, boom(), 23 * BAR, 1.1)
    place(bells, pluck(note("A4")) + pluck(note("E5")) * 0.7 + pluck(note("C5")) * 0.6, 23 * BAR, 0.9)

    wet = reverb(bells + fx * 0.3) * 0.35
    mono = drums * 0.9 + low * 0.8 + fx * 0.8 + bells * 0.55 + wet
    left = mono + pad_l * 0.22
    right = mono + pad_r * 0.22
    fade = np.ones(N)
    tail = int(1.2 * SR)
    fade[-tail:] = np.linspace(1, 0, tail) ** 1.5
    stereo = np.stack([left * fade, right * fade], axis=1)
    stereo /= np.max(np.abs(stereo)) + 1e-9
    stereo *= 0.89
    out_path.parent.mkdir(parents=True, exist_ok=True)
    sf.write(out_path, stereo.astype(np.float32), SR, subtype="PCM_16")
    print(f"wrote {out_path} · {N / SR:.2f}s · {SR} Hz stereo")


if __name__ == "__main__":
    main()
