---
name: stencil-surfaces
description: Check Terminal, Keep, Look and Pi Roam events, TSP editing and film imports using synthetic fixtures.
---

Use a clean HOME and loopback endpoint. Run `tools/stencil/run bjq .` on a synthetic JSON event and `tools/stencil/run btoml --help` for the configuration converter. Compare field names, types and order. Keep session bodies and account data out of fixtures. For CSV results use `tools/stencil/run stencil group outcome events.csv`.

Exercise a wrapped field with an emoji, resize the pane, scroll and send a replacement. Check UTF-16 offsets, the focused field and the scroll anchor. For film use `bterm film take.bin --out clip.mp4` on a fixed-size STNTAKE2 fixture and verify the frame count with ffprobe. Run the app-backed tests under tools/roam when a built app is available. Report skipped platform checks.
