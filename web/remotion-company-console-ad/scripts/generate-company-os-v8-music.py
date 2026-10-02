#!/usr/bin/env python3
"""Original score for V8, driven by the V8 timeline.

usage: generate-company-os-v8-music.py OUT.wav TOTAL CUTS_JSON TURN REVEAL GROOVE_START GROOVE_END END

  montage cuts (CUTS_JSON, seconds)  a felt pluck on every word cut
  until TURN                         soft sage-world pulse
  TURN .. REVEAL                     drop to a drone and a riser
  REVEAL                             boom and chord
  GROOVE_START .. GROOVE_END         warm arpeggios with a light kick
  END                                closing chord and tail

Placeholder music, not a licensed track.
"""

from __future__ import annotations

import importlib.util
import json
import sys
from pathlib import Path

import numpy as np
import soundfile as sf

here = Path(__file__)
spec = importlib.util.spec_from_file_location("v4", here.with_name("generate-company-os-v4-music.py"))
v4 = importlib.util.module_from_spec(spec)
spec.loader.exec_module(v4)  # type: ignore[union-attr]
spec7 = importlib.util.spec_from_file_location("v7", here.with_name("generate-company-os-v7-music.py"))
v7 = importlib.util.module_from_spec(spec7)
spec7.loader.exec_module(v7)  # type: ignore[union-attr]

SR = v4.SR


def main() -> None:
    out = Path(sys.argv[1])
    total = float(sys.argv[2])
    cuts = json.loads(sys.argv[3])
    turn, reveal, g0, g1, end = (float(x) for x in sys.argv[4:9])
    n = int(total * SR)
    music = np.zeros(n)
    fx = np.zeros(n)
    melody = ["A4", "C5", "E5", "G5", "E5", "D5", "C5", "E5", "A5", "G5", "E5", "D5"]
    for i, at in enumerate(cuts):
        v4.place(music, v7.felt(v4.note(melody[i % len(melody)])), at, 0.7)

    beat = 60 / 96
    at = cuts[6] + 0.3 if len(cuts) > 6 else 2.5
    while at < turn - 0.5:
        v4.place(music, v4.bass(v4.note("A1")) * 0.8, at, 0.35)
        v4.place(music, v4.hat(), at + beat / 2, 0.08)
        at += beat

    t = np.arange(int((reveal - turn + 0.5) * SR)) / SR
    drone = np.sin(2 * np.pi * 55 * t) * 0.5 * np.minimum(1, t / 0.4)
    v4.place(music, drone, turn, 0.6)
    v4.place(fx, v4.riser(max(0.5, reveal - turn)), turn, 0.45)
    v4.place(fx, v4.boom(), reveal, 1.0)
    for name, gain in (("A3", 0.8), ("E4", 0.7), ("C5", 0.6)):
        v4.place(music, v7.felt(v4.note(name), 1.4), reveal, gain)

    progression = ["Am", "F", "C", "G"]
    bar = 4 * beat
    i = 0
    at = g0
    while at < g1:
        chord = progression[i % 4]
        notes = v4.CHORDS[chord][1:5]
        for step in range(8):
            v4.place(music, v7.felt(v4.note(notes[step % 4]) * (2 if step % 2 else 1)), at + step * beat / 2, 0.3)
        for b in range(4):
            v4.place(music, v4.kick() * 0.5, at + b * beat, 0.45)
            v4.place(music, v4.hat(), at + b * beat + beat / 2, 0.1)
        v4.place(music, v4.bass(v4.note(v4.ROOTS[chord])), at, 0.45)
        at += bar
        i += 1

    v4.place(fx, v4.boom() * 0.7, end, 0.8)
    for name, gain in (("A3", 0.8), ("E4", 0.7), ("C5", 0.6), ("E5", 0.5)):
        v4.place(music, v7.felt(v4.note(name), 1.1), end, gain)

    wet = v4.reverb(music + fx * 0.4) * 0.35
    mix = music * 0.85 + fx * 0.7 + wet
    fade = np.ones(n)
    fade[-int(1.5 * SR):] = np.linspace(1, 0, int(1.5 * SR)) ** 1.5
    mix *= fade
    mix /= np.max(np.abs(mix)) + 1e-9
    mix *= 0.85
    out.parent.mkdir(parents=True, exist_ok=True)
    sf.write(out, np.stack([mix, mix], axis=1).astype(np.float32), SR, subtype="PCM_16")
    print(f"wrote {out} · {total:.1f}s · {len(cuts)} montage cuts")


if __name__ == "__main__":
    main()
