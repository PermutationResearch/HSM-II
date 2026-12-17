# Revision 02 — Preserve the reference

The user's correction: retain all the visuals of the supplied 44.93-second video and use the 63.53-second video's explanation. The first revision redesigned too much and used unacceptable robotic speech.

This edit uses the actual shorter video as its picture source, preserving every shot, typography animation, floating card, monitor, connector tile, particle field, transition and COS lockup. The last frame is extended by 0.067 seconds for exactly 45 seconds. The new explanation is spoken and included as optional subtitles. `--burn-in` adds plain caption text in the unused lower frame. The original narration is replaced rather than mixed underneath.

`edit.json` describes picture and narration timing. `build.py` creates captions, aligns replacement narration and exports the finished MP4. `generate_voice.py` uses local Kokoro-ONNX 0.6.0, the official v1.0 fp16 model, and the same `af_heart` voice at speed 0.95 as the source project. Inputs are `assets/voice-00.mp3` through `voice-09.mp3`. `assets/music.wav` is the existing V11 instrumental score used by the reference's source composition. The finished clip remains at its genuine source resolution (540 × 960); no artificial HD claim.

Run `python build.py` using the bundled Python interpreter referenced by the parent VS Code workspace. Requires FFmpeg and Pillow.

Regenerate the speech using `.voice-env/bin/python generate_voice.py`. The engine and model files live in this isolated project folder. The initial restore failed because disk space ran out; its incomplete download was removed and the official smaller model was installed successfully. No narration was sent to a cloud service.

Acceptance checks: 45.00 seconds, 30 fps, 1350 frames; source shot coverage complete; new narration only; caption area never covers the main product artwork; decode succeeds; inspect exported frames. Listen to the narration before accepting voice quality—technical audio statistics alone cannot verify it.

Lesson from the user's correction: “visuals from A, explanation from B” means preserve A's actual scenes and motion. A new visual interpretation or a fallback speech engine needs an explicit request. Here, verify preservation with an upper-frame comparison against the source and inspect `assets/voice-measurements.json` for the requested voice.

Audio timing correction: the initial FFmpeg delay-based mix stacked the ten takes at the beginning. Its narration track had zero speech energy at 4.5–5.5 seconds where the second take should have played. The corrected builder writes one PCM timeline at explicit sample offsets, rejects overlapping takes, and preserves silence in the gaps. Waveform verification confirms each scheduled interval matches its individual source take (correlation 1.000000), with no speech in the gaps. Output: `out/company-os-reference-edit-45s-sound-fixed.mp4`.
