"""Render an original, deterministic 45-second film, entirely locally."""
from pathlib import Path
import json
import math
import subprocess
import sys
import wave
import numpy as np
from PIL import Image, ImageDraw, ImageFont, ImageFilter

ROOT = Path(__file__).resolve().parent
STORY = json.loads((ROOT / 'story.json').read_text())
W, H, FPS = 1080, 1920, 30
INK, PAPER, CLAY, GRAY = '#191917', '#f3f1ec', '#b77552', '#797970'
FONT_DIR = Path('/System/Library/Fonts/Supplemental')
FONT_CACHE = {}


def font(size, bold=False, serif=False):
    key = (size, bold, serif)
    if key not in FONT_CACHE:
        name = 'Georgia.ttf' if serif else 'Arial Bold.ttf' if bold else 'Arial.ttf'
        FONT_CACHE[key] = ImageFont.truetype(str(FONT_DIR / name), size)
    return FONT_CACHE[key]


def ease(v):
    return 1 - (1 - max(0, min(1, v))) ** 3


def text(d, xy, value, size=32, color=INK, bold=False, serif=False):
    d.text(xy, value, font=font(size, bold, serif), fill=color, spacing=10)


def pill(d, x, y, value, dark=False, size=24):
    f = font(size)
    width = d.textlength(value, font=f) + 40
    d.rounded_rectangle((x, y, x + width, y + 48), radius=24,
                        fill=INK if dark else '#e8e5df')
    text(d, (x + 20, y + 10), value, size, '#ffffff' if dark else INK)


def card(im, bounds, title, sub=None):
    x, y, x2, y2 = bounds
    shadow = Image.new('RGBA', im.size)
    sd = ImageDraw.Draw(shadow)
    sd.rounded_rectangle((x + 5, y + 20, x2 + 5, y2 + 20), radius=28, fill=(25, 23, 20, 27))
    im.alpha_composite(shadow.filter(ImageFilter.GaussianBlur(24)))
    d = ImageDraw.Draw(im)
    d.rounded_rectangle(bounds, radius=28, fill='#ffffff', outline='#e3e0da', width=2)
    text(d, (x + 36, y + 32), title, 33, bold=True)
    if sub:
        text(d, (x + 36, y + 80), sub, 24, GRAY)
    return d


def check(d, x, y, active=True):
    d.ellipse((x, y, x + 34, y + 34), fill=INK if active else '#e3e0da')
    if active:
        d.line([(x + 9, y + 17), (x + 15, y + 23), (x + 25, y + 11)], fill='white', width=3)


def row(d, x, y, label, value, width=730):
    text(d, (x, y), label, 27, GRAY)
    text(d, (x + width - d.textlength(value, font=font(27, True)), y), value, 27, bold=True)
    d.line((x, y + 50, x + width, y + 50), fill='#ebe8e2', width=2)


def particles(im, t, ending=False):
    d = ImageDraw.Draw(im)
    for i in range(520):
        u, v = i % 40, i // 40
        x = 42 + u * 27
        y = 1150 + v * 35 + math.sin(u / 4 + t * 0.8) * 40 + math.sin(v / 3 + t) * 24
        a = int(55 + 80 * (0.5 + 0.5 * math.sin(u / 7 + v / 4 + t)))
        r = 1.5 + (v / 13) * 1.6
        d.ellipse((x - r, y - r, x + r, y + r), fill=(a, a - 6, a - 12))
    if not ending:
        for i, label in enumerate(['EMAIL', 'INVOICE', 'MESSAGE']):
            x = 80 + i * 325
            y = 900 + math.sin(t + i) * 15
            text(d, (x, y), label, 24, '#aaa59d')
            d.line((x, y + 55, x + 190, y + 55), fill=CLAY, width=2)


def visual(i, t):
    dark = i in (0, 8, 9)
    im = Image.new('RGBA', (W, H), '#0c0d0c' if dark else PAPER)
    d = ImageDraw.Draw(im)
    fg = '#f5f2eb' if dark else INK
    s = STORY[i]
    text(d, (90, 100), 'COMPANY OS', 25, fg, True)
    text(d, (90, 210), s['label'], 23, '#a59c91' if dark else GRAY)
    # Headline arrives as one readable unit rather than changing word by word.
    p = ease(t / 0.7)
    y = int(325 + (1 - p) * 34)
    text(d, (85, y), s['title'], 82 if i != 8 else 88, fg, True)
    offset = int((1 - ease((t - 0.25) / 0.75)) * 85)
    y0 = 720 + offset
    if dark:
        particles(im, t, i != 0)
        d = ImageDraw.Draw(im)
    if i == 0:
        text(d, (90, 660), 'From scattered signals\nto work you can trust.', 41, '#aaa59d')
        for n in range(3):
            x = 180 + n * 340
            yy = 1100 + n * 70
            d.line((x, yy, 540, 1490), fill=CLAY, width=3)
        d.ellipse((516, 1466, 564, 1514), fill=CLAY)
        text(d, (355, 1570), 'ONE SHARED RECORD', 25, fg)
    elif i == 1:
        # A ghost email folds into a task, with the same reference carried onward.
        d.rounded_rectangle((135, y0 - 30, 950, y0 + 495), radius=28, fill='#dedad1')
        d = card(im, (105, y0, 975, y0 + 510), 'Task #482', 'FROM EMAIL  /  NORTHWIND SUPPLY')
        text(d, (141, y0 + 153), 'Review invoice 2291', 45, bold=True)
        text(d, (141, y0 + 230), '$4,200', 78, bold=True)
        row(d, 141, y0 + 355, 'Human owner', 'Lena K.')
        pill(d, 141, y0 + 430, 'Evidence attached')
        text(d, (105, 1420), 'One task. One person accountable.', 32, GRAY)
    elif i == 2:
        pill(d, 115, y0 - 80, 'LENA K.  /  FINANCE LEAD', True)
        d = card(im, (105, y0, 975, y0 + 500), 'Finance Agent', 'PERMISSIONS SET BY YOUR COMPANY')
        labels = ['Read invoices', 'Match purchase orders', 'Prepare payments', 'Send payments']
        for n, label in enumerate(labels):
            yy = y0 + 150 + n * 78
            text(d, (145, yy), label, 33)
            active = n < 3
            d.rounded_rectangle((830, yy, 915, yy + 42), radius=21, fill=INK if active else '#ddd9d1')
            x = 889 if active else 853
            d.ellipse((x - 16, yy + 5, x + 16, yy + 37), fill='white')
        pill(d, 105, 1390, 'Money moves only with approval', True)
    elif i == 3:
        for n, title in enumerate(['Invoice 2291', 'Order PO-2291']):
            x = 105 + n * 455
            d = card(im, (x, y0, x + 415, y0 + 465), title, 'NORTHWIND SUPPLY')
            text(d, (x + 35, y0 + 165), '$4,200', 58, bold=True)
            text(d, (x + 35, y0 + 260), 'September order', 28, GRAY)
            for k in range(3):
                d.line((x + 35, y0 + 335 + k * 27, x + 345 - k * 25, y0 + 335 + k * 27), fill='#e8e5df', width=6)
        for n, label in enumerate(['Supplier', 'Amount', 'Order']):
            yy = 1290 + n * 65
            check(d, 350, yy, t > 0.6 + n * 0.45)
            text(d, (408, yy), label + ' matched', 30)
    elif i == 4:
        d = card(im, (105, y0, 975, y0 + 510), 'Your decision is needed', 'TASK #482 / FINANCE AGENT')
        text(d, (141, y0 + 145), 'Pay Northwind Supply', 43, bold=True)
        text(d, (141, y0 + 220), '$4,200', 80, bold=True)
        row(d, 141, y0 + 337, 'Decides', 'Lena K.')
        yes = t > 1.8
        pill(d, 141, y0 + 422, 'Approved by Lena K.' if yes else 'Approve payment', True, 29)
        if yes:
            check(d, 860, y0 + 425)
        text(d, (105, 1420), 'Authority stays with a person.', 35, GRAY)
    elif i == 5:
        d = card(im, (105, y0 - 25, 975, y0 + 590), 'Receipt R-4821', 'TASK #482 / HISTORY + EVIDENCE')
        labels = ['Request received', 'Assigned to Lena K.', 'Matched to PO-2291', 'Approved by Lena K.', 'Payment prepared']
        d.line((162, y0 + 156, 162, y0 + 475), fill=CLAY, width=3)
        for n, label in enumerate(labels):
            yy = y0 + 130 + n * 78
            check(d, 145, yy, t > n * 0.35)
            text(d, (207, yy), label, 30)
            text(d, (838, yy), ['09:12', '09:13', '09:20', '10:41', '10:42'][n], 24, GRAY)
        pill(d, 143, y0 + 523, 'invoice-2291.pdf  +  PO-2291.pdf', False, 23)
    elif i == 6:
        d = card(im, (125, y0, 955, y0 + 300), 'Company memory', 'LEARNED FROM TASK #482')
        text(d, (161, y0 + 139), 'Match Northwind invoices\nto a purchase order first.', 38, bold=True)
        d.line((540, y0 + 303, 540, y0 + 365), fill=CLAY, width=3)
        reviewed = t > 2
        d = card(im, (125, y0 + 370, 955, y0 + 575), 'Reviewed by Lena K.' if reviewed else 'Waiting for review')
        pill(d, 161, y0 + 475, 'Available for next time' if reviewed else 'Not used yet', reviewed)
    elif i == 7:
        d = card(im, (105, y0, 975, y0 + 480), 'Model change', 'SAME TESTS / YOUR COMPANY')
        for n, label in enumerate(['Current model', 'Candidate model']):
            yy = y0 + 157 + n * 145
            text(d, (145, yy), label, 33, bold=True)
            passed = 18 if n == 0 else min(18, int(max(0, t - 0.2) * 7))
            for k in range(18):
                x = 145 + k * 42
                d.ellipse((x, yy + 57, x + 24, yy + 81), fill=INK if k < passed else '#e9e6e0')
        pill(d, 105, 1370, 'Tests passed' if t > 2.8 else 'Testing before promotion', t > 2.8, 28)
    elif i == 8:
        for n, label in enumerate(['Email', 'Calendar', 'Files', 'CRM']):
            x, yy = 105 + (n % 2) * 455, 870 + (n // 2) * 140
            d.rounded_rectangle((x, yy, x + 415, yy + 110), radius=20, fill='#1e201d', outline='#43433b', width=2)
            text(d, (x + 32, yy + 30), label, 37, fg)
        text(d, (105, 1260), 'The tools you already use.\nThe control you keep.', 37, '#aaa59d')
    elif i == 9:
        # Original typographic lockup, deliberately not a traced reference logo.
        text(d, (83, 700), 'COS', 280, '#f5f2eb', True)
        d.line((90, 1040, 980, 1040), fill=CLAY, width=4)
        text(d, (90, 1100), 'Work you can trust.', 58, '#f5f2eb', serif=True)
        text(d, (90, 1670), 'Your company. In command.', 31, '#aaa59d')
    # One copper thread runs through the film and doubles as exact progress.
    d = ImageDraw.Draw(im)
    d.line((90, 1812, 990, 1812), fill='#34362e' if dark else '#d8d3ca', width=3)
    global_t = s['start'] + t
    x = 90 + 900 * global_t / 45
    d.line((90, 1812, x, 1812), fill=CLAY, width=4)
    d.ellipse((x - 7, 1805, x + 7, 1819), fill=CLAY)
    text(d, (90, 1840), 'HUMAN + AI WORK', 20, '#aaa59d' if dark else GRAY)
    text(d, (920, 1840), f'{i + 1:02}/10', 20, '#aaa59d' if dark else GRAY)
    return im.convert('RGB')


def frame_at(f):
    time = f / FPS
    i = next((j for j, s in enumerate(STORY) if time < s['end']), 9)
    local = time - STORY[i]['start']
    im = visual(i, local)
    # Brief soft handoff between light scenes; decisive cuts into dark chapters.
    if i > 1 and i < 8 and local < 0.22:
        before = visual(i - 1, STORY[i - 1]['end'] - STORY[i - 1]['start'] - 0.01)
        im = Image.blend(before, im, ease(local / 0.22))
    return im


def audio():
    rate = 48000
    length = 45 * rate
    mix = np.zeros(length, dtype=np.float64)
    for i, s in enumerate(STORY):
        aiff = ROOT / 'public' / f'voice-{i}.aiff'
        wav = aiff.with_suffix('.wav')
        cached_script = aiff.with_suffix('.txt')
        if (not aiff.exists() or aiff.stat().st_size < 1000
                or not cached_script.exists() or cached_script.read_text() != s['voice']):
            subprocess.run(['say', '-v', 'Samantha', '-r', '178', '-o', str(aiff), s['voice']], check=True)
            cached_script.write_text(s['voice'])
        duration = float(subprocess.check_output(['ffprobe', '-v', 'error', '-show_entries', 'format=duration', '-of', 'csv=p=0', str(aiff)]))
        available = s['end'] - s['start'] - 0.45
        speed = max(1, duration / available)
        subprocess.run(['ffmpeg', '-v', 'error', '-y', '-i', str(aiff), '-af', f'atempo={speed:.5f}', '-ar', str(rate), '-ac', '1', '-c:a', 'pcm_s16le', str(wav)], check=True)
        with wave.open(str(wav)) as w:
            samples = np.frombuffer(w.readframes(w.getnframes()), dtype=np.int16).astype(np.float64) / 32768
        start = int((s['start'] + 0.18) * rate)
        end = min(length, start + len(samples))
        mix[start:end] += samples[:end - start] * 0.9
    # Original restrained score: warm suspended chords and a felt-like arpeggio.
    music = np.zeros(length)
    chords = [[130.81, 196, 261.63, 329.63], [110, 164.81, 220, 293.66], [87.31, 130.81, 174.61, 261.63], [98, 146.83, 196, 293.66]]
    for beat in range(60):
        start = int(beat * 0.75 * rate)
        count = min(int(2.3 * rate), length - start)
        tt = np.arange(count) / rate
        freq = chords[(beat // 8) % 4][beat % 4] * 2
        env = (1 - np.exp(-tt * 45)) * np.exp(-tt * 2.8)
        note = (np.sin(2 * np.pi * freq * tt) + 0.2 * np.sin(4 * np.pi * freq * tt)) * env * 0.065
        music[start:start + count] += note
    for n in range(6):
        start = n * 8 * rate
        count = min(9 * rate, length - start)
        tt = np.arange(count) / rate
        env = np.minimum(1, tt / 1.6) * np.minimum(1, (count / rate - tt) / 2)
        for frequency in chords[n % 4]:
            music[start:start + count] += np.sin(2 * np.pi * frequency * tt) * env * 0.008
    timeline = np.arange(length) / rate
    fade = np.minimum(1, timeline / 1.2) * np.minimum(1, (45 - timeline) / 1.5)
    mix = (mix + music) * np.maximum(0, fade)
    peak = np.max(np.abs(mix))
    mix *= min(1, 0.91 / max(peak, 1e-8))
    with wave.open(str(ROOT / 'public' / 'soundtrack.wav'), 'wb') as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(rate)
        w.writeframes((mix * 32767).astype('<i2').tobytes())
    captions = []
    def timestamp(seconds):
        ms = round(seconds * 1000)
        return f'{ms // 3600000:02}:{ms // 60000 % 60:02}:{ms // 1000 % 60:02},{ms % 1000:03}'
    for i, scene in enumerate(STORY):
        with wave.open(str(ROOT / 'public' / f'voice-{i}.wav')) as w:
            duration = w.getnframes() / w.getframerate()
        start = scene['start'] + 0.18
        end = min(scene['end'] - 0.12, start + duration)
        captions.append(f'{i + 1}\n{timestamp(start)} --> {timestamp(end)}\n{scene["voice"]}\n')
    (ROOT / 'out' / 'captions.srt').write_text('\n'.join(captions))


def main():
    (ROOT / 'out').mkdir(exist_ok=True)
    (ROOT / 'public').mkdir(exist_ok=True)
    previews = []
    for i, s in enumerate(STORY):
        im = frame_at(int((s['start'] + min(3, (s['end'] - s['start']) / 2)) * FPS))
        im.save(ROOT / 'out' / f'scene-{i + 1:02}.jpg', quality=92)
        im.thumbnail((270, 480))
        previews.append(im)
    board = Image.new('RGB', (1350, 960), PAPER)
    for i, im in enumerate(previews):
        board.paste(im, ((i % 5) * 270, (i // 5) * 480))
    board.save(ROOT / 'out' / 'storyboard.jpg', quality=95)
    if '--stills' in sys.argv:
        return
    audio()
    output = ROOT / 'out' / 'company-os-trust-45s.mp4'
    proc = subprocess.Popen(['ffmpeg', '-v', 'error', '-y', '-f', 'rawvideo', '-pix_fmt', 'rgb24', '-s', f'{W}x{H}', '-r', str(FPS), '-i', '-', '-i', str(ROOT / 'public' / 'soundtrack.wav'), '-c:v', 'libx264', '-preset', 'fast', '-crf', '19', '-pix_fmt', 'yuv420p', '-c:a', 'aac', '-b:a', '192k', '-t', '45', '-movflags', '+faststart', str(output)], stdin=subprocess.PIPE)
    try:
        for f in range(45 * FPS):
            proc.stdin.write(frame_at(f).tobytes())
            if f % 150 == 0:
                print(f'Rendered {f}/{45 * FPS} frames', flush=True)
        proc.stdin.close()
        if proc.wait() != 0:
            raise RuntimeError('FFmpeg render failed')
    except BaseException:
        proc.kill()
        raise
    print(output, flush=True)


if __name__ == '__main__':
    main()
