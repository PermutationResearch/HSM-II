#!/usr/bin/env python3
"""Struck-object sound design for V17: every Company OS action is an object you strike.

usage: generate-company-os-v17-strikes.py src/v17/beats.json OUT.wav

Reads the same beats.json the Remotion composition uses, so every sound lands on
its visual strike. Everything is synthesized here (modal synthesis: sums of
damped sinusoids at a material's partial ratios, plus shaped noise for contact);
there are no samples and no music.

  request  paper envelope tap        task     wooden block + pencil tick
  limit    padlock latch             approve  key thock + glass tap
  receipt  three paper taps, printer replay   ratchet: one tick per ring
  memory   two bubbles               end      marimba per letter, a bowl
"""

from __future__ import annotations

import json
import sys

import numpy as np
import soundfile as sf

SR = 48000
rng = np.random.default_rng(17)
Part = tuple[float, np.ndarray, float]


def span(seconds: float) -> np.ndarray:
    return np.arange(int(seconds * SR)) / SR


def modal(f: float, ratios: list[float], amps: list[float], decays: list[float], seconds: float) -> np.ndarray:
    t = span(seconds)
    y = np.zeros_like(t)
    for ratio, amp, decay in zip(ratios, amps, decays):
        if f * ratio < SR / 2:
            y += amp * np.exp(-t / decay) * np.sin(2 * np.pi * f * ratio * t + rng.uniform(0, 2 * np.pi))
    return y * np.minimum(1, t / 0.0006)


def band(x: np.ndarray, lo: float, hi: float) -> np.ndarray:
    spectrum = np.fft.rfft(x)
    freqs = np.fft.rfftfreq(len(x), 1 / SR)
    spectrum[(freqs < lo) | (freqs > hi)] = 0
    return np.fft.irfft(spectrum, len(x))


def click(seconds: float = 0.006, lo: float = 2000, hi: float = 7000, tau: float = 0.0012) -> np.ndarray:
    t = span(seconds)
    y = band(rng.standard_normal(len(t)) * np.exp(-t / tau), lo, hi)
    return y / (np.max(np.abs(y)) + 1e-9)


def paper() -> list[Part]:
    t = span(0.25)
    noise = band(rng.standard_normal(len(t)), 900, 7000)
    env = np.exp(-t / 0.018) + 0.35 * np.exp(-np.maximum(0, t - 0.03) / 0.02) * (t > 0.03)
    rustle = noise * env
    return [(0, rustle / np.max(np.abs(rustle)), 0.5), (0, modal(170, [1, 2.1], [1, 0.3], [0.035, 0.02], 0.25), 0.8)]


def wood(f: float) -> list[Part]:
    return [(0, click(lo=1500, hi=6000), 0.25), (0, modal(f, [1, 2.46, 3.93, 5.6], [1, 0.45, 0.22, 0.1], [0.1, 0.05, 0.03, 0.018], 0.5), 0.8)]


def tap(f: float) -> list[Part]:
    return [(0, click(lo=1200, hi=5000), 0.3), (0, modal(f, [1, 2.46, 3.93], [1, 0.4, 0.2], [0.07, 0.04, 0.02], 0.4), 0.7)]


def latch() -> list[Part]:
    return [
        (0, click(lo=2500, hi=8000), 0.5),
        (0.026, click(lo=2000, hi=6000), 0.7),
        (0.026, modal(2150, [1, 1.58, 2.31, 3.14], [1, 0.6, 0.4, 0.25], [0.32, 0.22, 0.15, 0.1], 1.6), 0.18),
        (0.026, modal(128, [1, 2.3], [1, 0.3], [0.07, 0.03], 0.4), 0.9),
    ]


def key() -> list[Part]:
    return [
        (0, click(lo=2000, hi=6500), 0.45),
        (0.004, modal(190, [1, 2.2, 3.7], [1, 0.35, 0.15], [0.05, 0.03, 0.02], 0.4), 1.0),
        (0.012, modal(1318.5, [1, 2.32, 4.25, 6.63], [1, 0.4, 0.2, 0.1], [0.7, 0.4, 0.22, 0.1], 3), 0.22),
        (0.11, click(lo=3000, hi=8000), 0.25),
    ]


def printer(seconds: float, count: int = 16) -> list[Part]:
    return [(i * seconds / count, click(0.004, 2500, 6500, 0.0008), 0.28 * (0.7 + 0.3 * rng.random())) for i in range(count)]


def tick(i: int) -> list[Part]:
    f = 2600 * (1 + 0.012 * i)
    return [(0, modal(f, [1, 1.5, 2.2], [1, 0.5, 0.25], [0.03, 0.02, 0.012], 0.2), 0.35), (0, click(0.003, 3000, 9000, 0.0006), 0.15)]


def bubble(f0: float, gain: float) -> list[Part]:
    t = span(0.3)
    phase = 2 * np.pi * np.cumsum(f0 * (1 + 2.4 * t)) / SR
    y = np.sin(phase) * np.exp(-t / 0.05) * np.minimum(1, t / 0.002)
    return [(0, y, gain), (0, click(0.003, 1500, 5000), 0.08 * gain)]


def marimba(f: float) -> list[Part]:
    return [(0, modal(f, [1, 3.99, 9.9], [1, 0.3, 0.1], [0.6, 0.12, 0.04], 3.6), 0.55), (0, click(0.01, 200, 2500, 0.002), 0.1)]


def bowl(f: float) -> list[Part]:
    return [(0, modal(f, [1, 1.004, 2.71, 5.15, 8.43], [1, 0.8, 0.45, 0.2, 0.08], [4, 4, 2.2, 1.2, 0.6], 9), 0.5), (0, modal(90, [1], [1], [0.08], 0.4), 0.5)]


PENTATONIC = [523.25, 587.33, 659.26, 783.99, 880.0, 1046.5, 1174.66, 1318.51, 1567.98]


def main() -> None:
    cfg = json.load(open(sys.argv[1]))
    out = sys.argv[2]
    fps, beat, strike = cfg["fps"], cfg["beat"], cfg["strike"]
    end = cfg["end"]
    dry = np.zeros(int((end["total"] / fps + 1) * SR))

    def place(parts: list[Part], at: float, gain: float = 1.0) -> None:
        for offset, x, g in parts:
            i = int((at + offset) * SR)
            n = min(len(x), len(dry) - i)
            if n > 0:
                dry[i : i + n] += x[:n] * g * gain

    for b, spec in enumerate(cfg["beats"]):
        s = (b * beat + strike) / fps
        kind = spec["id"]
        if kind == "request":
            place(paper(), s)
        elif kind == "task":
            place(wood(640), s)
            place(tap(1500), s + 28 / fps, 0.5)
        elif kind == "limit":
            place(latch(), s)
        elif kind == "approve":
            place(key(), s)
        elif kind == "receipt":
            for k, hit in enumerate(spec["hits"]):
                place(tap([880, 740, 620][k % 3]), s + hit / fps)
            place(printer(45 / fps), s + 40 / fps)
        elif kind == "replay":
            for j in range(cfg["ringCount"]):
                place(tick(j), s + j * cfg["ringGap"] / fps)
        elif kind == "memory":
            place(bubble(520, 1.0), s)
            place(bubble(760, 0.6), s + 0.13)

    e = end["start"] / fps
    for i in range(end["letters"]):
        place(marimba(PENTATONIC[i % len(PENTATONIC)]), e + (end["firstHit"] + i * end["hitGap"]) / fps)
    place(bowl(196), e + end["settle"] / fps)

    # A small room: exponentially decaying noise impulse response, mixed low.
    ir_t = span(1.4)
    ir = rng.standard_normal(len(ir_t)) * np.exp(-ir_t / 0.3)
    nfft = 1 << int(np.ceil(np.log2(len(dry) + len(ir))))
    wet = np.fft.irfft(np.fft.rfft(dry, nfft) * np.fft.rfft(ir, nfft), nfft)[: len(dry)]
    wet *= np.sqrt(np.mean(dry**2) / (np.mean(wet**2) + 1e-12)) * 0.35
    mix = dry + wet
    fade = np.minimum(1, (len(mix) - np.arange(len(mix))) / (0.5 * SR))
    mix *= fade
    mix *= 10 ** (-3 / 20) / np.max(np.abs(mix))
    sf.write(out, np.stack([mix, mix], axis=1), SR, subtype="PCM_16")
    print(f"wrote {out} {len(mix) / SR:.2f}s")


if __name__ == "__main__":
    main()
