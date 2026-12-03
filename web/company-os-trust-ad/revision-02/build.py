"""Preserve the user's reference footage; replace its narration and add captions."""
import json
from pathlib import Path
import subprocess
import sys
import wave
import array
from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parent
EDIT = json.loads((ROOT / 'edit.json').read_text())
SCENES = EDIT['scenes']
FONT = '/System/Library/Fonts/Supplemental/Arial.ttf'


def run(args):
    subprocess.run(args, check=True)


def stamp(seconds):
    ms = round(seconds * 1000)
    return f'{ms // 3600000:02}:{ms // 60000 % 60:02}:{ms // 1000 % 60:02},{ms % 1000:03}'


def caption_layers():
    font = ImageFont.truetype(FONT, 23)
    for i, scene in enumerate(SCENES):
        image = Image.new('RGBA', (540, 960))
        d = ImageDraw.Draw(image)
        lines = []
        line = ''
        for word in scene['text'].split():
            candidate = (line + ' ' + word).strip()
            if d.textlength(candidate, font=font) > 452:
                lines.append(line)
                line = word
            else:
                line = candidate
        if line:
            lines.append(line)
        height = 30 * len(lines) + 36
        y = 790 - height / 2
        # A compact lower caption panel, in unused space beneath the artwork.
        color = '#f7f5ef' if i < 2 else '#171715'
        for n, value in enumerate(lines):
            width = d.textlength(value, font=font)
            d.text(((540 - width) / 2, y + 16 + n * 30), value, font=font, fill=color)
        image.save(ROOT / 'assets' / f'caption-{i:02}.png')


def speech():
    timed = []
    rate = 48000
    track = array.array('h', [0]) * (45 * rate)
    previous_end = 0
    for i, scene in enumerate(SCENES):
        path = ROOT / 'assets' / f'voice-{i:02}.wav'
        if not path.exists():
            raise RuntimeError(f'Missing replacement voice: {path}')
        pcm = path.with_name(f'voice-{i:02}-48k.wav')
        run(['ffmpeg', '-v', 'error', '-y', '-i', str(path), '-ar', str(rate), '-ac', '1', '-c:a', 'pcm_s16le', str(pcm)])
        with wave.open(str(pcm)) as source:
            samples = array.array('h', source.readframes(source.getnframes()))
        if sys.byteorder != 'little':
            samples.byteswap()
        start = round((scene['start'] + .12) * rate)
        end = start + len(samples)
        if start < previous_end or end > round((scene['end'] - .08) * rate):
            raise RuntimeError(f'Voice scene {i} overlaps its scene boundary; regenerate the take.')
        track[start:end] = samples
        previous_end = end
        timed.append((start / rate, end / rate, scene['text']))
    # One PCM track with explicit silence between takes. Do not depend on adelay:
    # the installed FFmpeg build placed delayed takes at the beginning of the mix.
    peak = max(abs(sample) for sample in track)
    gain = min(2.5, (32767 * .8) / max(1, peak))
    track = array.array('h', (round(sample * gain) for sample in track))
    if sys.byteorder != 'little':
        track.byteswap()
    with wave.open(str(ROOT / 'assets' / 'narration.wav'), 'wb') as output:
        output.setnchannels(1)
        output.setsampwidth(2)
        output.setframerate(rate)
        output.writeframes(track.tobytes())
    srt = '\n'.join(f'{i + 1}\n{stamp(start)} --> {stamp(end)}\n{text}\n' for i, (start, end, text) in enumerate(timed))
    (ROOT / 'out' / 'captions.srt').write_text(srt)
    return timed


def main():
    (ROOT / 'assets').mkdir(exist_ok=True)
    (ROOT / 'out').mkdir(exist_ok=True)
    caption_layers()
    if '--captions-only' in sys.argv:
        return
    timed = speech()
    args = ['ffmpeg', '-v', 'error', '-y', '-i', EDIT['visual_source'], '-i', str(ROOT / 'assets' / 'narration.wav'), '-i', str(ROOT / 'assets' / 'music.wav')]
    burn_in = '--burn-in' in sys.argv
    if burn_in:
        for i in range(len(SCENES)):
            args += ['-loop', '1', '-i', str(ROOT / 'assets' / f'caption-{i:02}.png')]
    args += ['-i', str(ROOT / 'out' / 'captions.srt')]
    graph = ['[0:v]tpad=stop_mode=clone:stop_duration=0.1,fps=30,format=yuv420p[pic0]']
    if burn_in:
        for i, (start, end, _) in enumerate(timed):
            graph.append(f"[pic{i}][{i + 3}:v]overlay=0:0:enable='between(t,{start:.6f},{end:.6f})'[pic{i + 1}]")
    graph += ['[2:a]atrim=duration=45,aresample=48000,volume=0.22,afade=t=out:st=43:d=2[music]', '[1:a][music]amix=inputs=2:normalize=0,alimiter=limit=0.89[audio]']
    picture = f'[pic{len(SCENES)}]' if burn_in else '[pic0]'
    caption_input = len(SCENES) + 3 if burn_in else 3
    filename = 'company-os-reference-edit-45s-captioned.mp4' if burn_in else 'company-os-reference-edit-45s-sound-fixed.mp4'
    args += ['-filter_complex', ';'.join(graph), '-map', picture, '-map', '[audio]', '-map', f'{caption_input}:s', '-c:v', 'libx264', '-preset', 'fast', '-crf', '18', '-pix_fmt', 'yuv420p', '-c:a', 'aac', '-b:a', '192k', '-c:s', 'mov_text', '-metadata:s:s:0', 'language=eng', '-t', '45', '-movflags', '+faststart', str(ROOT / 'out' / filename)]
    run(args)
    print(ROOT / 'out' / filename)


if __name__ == '__main__':
    main()
