# Company OS — A chain of trust

An original 45-second vertical ad inspired by the supplied 44.93-second visual reference and 63.53-second explanation. Warm paper, floating interface cards, dark particle bookends, a moving copper thread, and a single invoice carried through the story.

Open this folder in Visual Studio Code or Cursor. Edit `story.json` for copy and timing; edit `render.py` for graphics, motion, narration, and the original musical score. The default build task renders the film. Requires Python 3, Pillow, NumPy, FFmpeg, and macOS `say`. Set the VS Code Python interpreter to an environment with the requirements installed.

Run `python render.py`. Output: `out/company-os-trust-45s.mp4`, 1080 × 1920, 30 fps, H.264 / AAC. Run `python render.py --stills` for a storyboard only.

Open `company-os-trust-ad.code-workspace` to use the bundled local Python interpreter on this machine. Narration captions are exported as `out/captions.srt`.

The interfaces are illustrative product storytelling, not footage of a live payment or a customer testimonial. Narration is locally synthesized; the instrumental score is generated from original oscillators and notes. No source video pixels or source audio are reused.
