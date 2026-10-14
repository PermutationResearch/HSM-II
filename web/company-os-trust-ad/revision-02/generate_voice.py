"""Generate narration with the same local Kokoro af_heart voice as the reference."""
from pathlib import Path
import json
import subprocess
import soundfile as sf
from kokoro_onnx import Kokoro

ROOT = Path(__file__).resolve().parent
EDIT = json.loads((ROOT / 'edit.json').read_text())
engine = Kokoro(str(ROOT / 'models' / 'kokoro-v1.0.fp16.onnx'), str(ROOT / 'models' / 'voices-v1.0.bin'))
measured = []
for i, scene in enumerate(EDIT['scenes']):
    # Whole scene takes, with natural clause pauses; no Apple Speech fallback.
    samples, rate = engine.create(scene['text'], voice='af_heart', speed=0.95, lang='en-us')
    seconds = len(samples) / rate
    print(f'{i:02}: {seconds:.3f}s / {scene["end"] - scene["start"]:.3f}s — {scene["text"]}', flush=True)
    wav = ROOT / 'assets' / f'voice-{i:02}.wav'
    sf.write(wav, samples, rate)
    subprocess.run(['ffmpeg', '-v', 'error', '-y', '-i', str(wav), '-c:a', 'libmp3lame', '-b:a', '192k', str(wav.with_suffix('.mp3'))], check=True)
    measured.append({'scene': i, 'seconds': seconds, 'voice': 'af_heart', 'speed': 0.95, 'text': scene['text']})
(ROOT / 'assets' / 'voice-measurements.json').write_text(json.dumps(measured, indent=2))
