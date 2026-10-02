# Company OS explainer

`CompanyOSExplainer` is a 16:9 Remotion film that introduces Company OS, maps
the request path through the code, follows a task question into a worker turn,
shows the core objects, and explains PostgreSQL join-order planning. The
composition uses keyframed points of focus, a camera that follows the query,
layered diagrams, and quiet transitions.

## Product-UI cut (current `CompanyOSExplainer`)

`CompanyOSExplainer` now renders the product-UI cut in `src/explainer/`. It
keeps the same nine scenes, narration, and measured timings, so the recorded
voice stays in sync, but each scene shows the product doing the work: an
AgentChat question turning into an owned task, the people/agents/tasks/evidence
hub, the request route, the Company → Goal → Task → Run chain with memory and
a policy gate, the live query pipeline, the source trace with a cancel control,
the join-order trees, a run page where the next move is chosen, and a
capability grid. Visual beats are keyed to each narration sentence's start
frame (the same weights the caption track uses). Names such as Acme Studio,
Lena K., and task #482 are fictional demo data.

The earlier diagram-only cut remains available as `CompanyOSExplainerV1`
(`src/CompanyOSExplainer.tsx`).

UI sources: icons come from [lucide-react](https://github.com/lucide-icons/lucide)
(ISC). The animated beam, border beam, number ticker, and dot pattern follow
[Magic UI](https://github.com/magicuidesign/magicui) (MIT) patterns, but they
are reimplemented as frame-driven Remotion code in `src/explainer/primitives.tsx`,
because CSS and framer-motion animations do not render frame-accurately.

## Version XVII: struck objects (`CompanyOSV17`, 30 s, 60 fps)

After Daniel White's cuelume film. Every Company OS action is a physical object drawn from stacked contour lines on near-black:

- email envelope → task keycap → padlock → approve pill → receipt slips → replay torus of rings → memory sphere.

A clay dot drops onto each object. The object flushes warm, jolts or presses, then settles, and one struck sound plays.

- **Captions:** real Company OS MCP tool names written as calls with simplified arguments (`company_os.create_task("Pay Northwind")`), typed in Geist Mono. A clay marker sweeps behind the argument on the strike; the text itself is never clay.
- **End:** an extruded outline "Company OS" wordmark. The dot hops across the letters, one marimba note per letter, and settles as the full stop, followed by "AI that works for your company."
- **Sound:** fully synthesized by `scripts/generate-company-os-v17-strikes.py`, using modal synthesis and shaped noise. There is no voice, no music and no samples:
  - paper tap, wood block, padlock latch, key thock with a glass tap;
  - three paper taps plus a printer for the receipt;
  - a ratchet tick for each ring;
  - two bubbles for memory;
  - marimba and a singing bowl at the end.
- **Timing:** both the synth and the composition read one `src/v17/beats.json`. Measured onsets sit a constant 42 ms after the strike frames.
- **Mix:** about -19.8 LUFS integrated; the reference measures -23.
- **Output:** `out/company-os-v17.mp4` and `out/company-os-v17-quicktime.mp4`.

## Version XVI: voiced, after Boxd.sh and Claude Opus 4.6 (`CompanyOSV16`, 54 s)

V15 had no voice and did not land, so V16 is a remake: a voiced one-minute explainer. The structure follows the Boxd.sh "in 60 seconds" film, and the paper collage, folders and rotating end-card phrases follow the Claude Opus 4.6 film.

- **Captions:** bottom-left, word-by-word from measured ASR timing (`src/v16/words.ts`, 135/135 words matched). Key words get a clay marker behind ink or ivory text. Text is never clay.
- **Hero:** an ivory iso tile on dark with a clay glow. It becomes an organic tile field, and agents light cells only inside a dashed "your limit" line.
- **Scenes:** exploded layer diagram (goals, people, rules, work) → email, call-note and chat paper collage folding into tiles → task card (owner, due date, evidence) → agent field → the fence (read, draft, match versus locked spend money and make promises) → a tile rises and waits for a person → Approve pill with ripple, then a receipt slip → replay clock scrub with an event log → memory filed into folders → connectors → white end card, "Company OS" plus rotating phrase chips.
- **Transitions:** dissolves only between scenes of the same tone; dark↔light changes are hard cuts, so there is no grey mid-frame.
- **Voice:** Kokoro af_heart at speed 1.0 (`public/company-os-v16/voiceover.wav`).
- **Music:** v8 generator, loudnorm I=-22.
- **Final mix:** -16.2 LUFS integrated, -2.4 dB peak.
- **Output:** `out/company-os-v16.mp4` and `out/company-os-v16-quicktime.mp4`.
- **Demo data:** Northwind invoice 2291, Lena K. and Maya are fictional. The film uses no metrics and no testimonials.

## Version XV: the Claude grammar, minimal (`CompanyOSV15`, 37 s)

Modelled on the Claude Opus 5.5 launch film (reference in ~/Downloads). Every
shot is a horizon: the rim of a material, here drawn in code (paper with pencil
hatching, clay grain, scattered dots, growth rings, ink with stars, the horizon
glow). One serif phrase rests on each rim and is handed from horizon to horizon.
There is no narrator; the film is music-led.

The palette is warm ivory, ink, and one clay accent. The accent is used only on
shapes; type stays ink or ivory.

| Movement | Phrases and motion |
|---|---|
| I | "Your company" / "knows more" / "than any one person." |
| II | "But it's scattered" (the paper horizon shatters into shards) / "across tools, threads, and heads." (line icons draw themselves on the rim) |
| III | Dots converge in the dark: "What if it all came together?" Then the horizon glow reveals "Company OS", and a clay iris wipes into the shards flying back into a perfect clay arc: "gives your AI the whole picture." |
| IV | "Every request, owned." (a card settles onto the rim) / "Every step, recorded." (a clay dot travels the rim and lights the timestamped ticks) / "Every decision, yours." (the cursor presses a clay Approve pill, which ripples into "Approved") |
| V | "There's / a better way / to run a company." in fast cuts, then the glow end card: "Company OS. Your company, thinking clearly." |

**Motion:**
- Rims rise and slowly drift, rotate and push in.
- Words rise out of a mask and sharpen from blur.
- Transitions are hard cuts on the beat, rising horizons, and a clay iris.
- A light film grain sits over everything.

The score is the V8 generator, fed V15's cut times (a pluck on each cut, a
riser into the turn, a boom on the reveal, a groove under the product beats).

```bash
~/.cache/kokoro-onnx/venv/bin/python scripts/generate-company-os-v8-music.py public/company-os-v15/music-raw.wav 37.0 '[1.333,3.333,5.133,7.467,9.933,29.267,30.133,31.2]' 13.133 15.533 18.333 29.267 33.267
ffmpeg -i public/company-os-v15/music-raw.wav -af loudnorm=I=-18:TP=-2:LRA=9 -ar 48000 public/company-os-v15/music.wav
npx remotion render src/index.ts CompanyOSV15 out/company-os-v15.mp4
```

## Version XIV: "The glue" (`CompanyOSV14`, 58 s)

A human story, not a product tour. It is 11:48 PM. Maya runs a twelve-person
company and is still the glue between its tools: messages from Omar, Ana, the
bank and Lena stack up. Her AI writes the email with literal blanks where
company knowledge should be ("approved by [ ? ]", "As we promised on Tuesday,
[ ? ]"). "So Maya becomes the glue." Then four hard cuts: Copying, Pasting,
Chasing, Remembering.

After silence and black comes the question, "What if your AI actually *worked
for* your company?" A sunrise leads into the warm morning brief: "Good morning,
Maya. One thing needs you today." It shows the overnight log (four agents) and
the limits she set, and the payment waits for her *yes*. She taps Approve, the
receipt is saved, and "Remembered: Riverline was promised delivery by Friday."

The pull: "The next great companies will work this way. Not with more people.
Without the *glue work*." Then "The only question is whether *yours* is one of
them." The end card sits on the horizon glow: "Company OS. AI that works for
your company."

The FOMO is kept honest: there are no statistics, and the film never claims
that anyone already works this way. Emphasis is italic serif only (a new
`emphasis` prop on `Spoken` in `src/v14/kit.tsx`). Word timing is measured.

```bash
KOKORO_SPEED=0.92 VOICE_STORY=src/v14/story.ts VOICE_EXPORT=V14_SCENES VOICE_PREFIX=V14 VOICE_SEGMENTS=out/company-os-v14-voice VOICE_OUT=public/company-os-v14/voiceover.wav VOICE_TIMELINE=src/v14/timeline.ts VOICE_LEAD=8 VOICE_HOLD=10 VOICE_CLOSE_HOLD=96 node --experimental-strip-types scripts/generate-company-os-v3-voice.mjs
~/.cache/kokoro-onnx/venv/bin/python scripts/generate-company-os-v7-music.py public/company-os-v14/music-raw.wav 58.5 26.73 41.53 47.27
ffmpeg -i public/company-os-v14/music-raw.wav -af loudnorm=I=-21:TP=-3:LRA=9 -ar 48000 public/company-os-v14/music.wav
<takeframe-asr> public/company-os-v14/voiceover.wav > asr/v14-voiceover.words.json
node --experimental-strip-types scripts/align-words.mjs --story src/v14/story.ts --export V14_SCENES --timeline src/v14/timeline.ts --prefix V14 --asr asr/v14-voiceover.words.json --out src/v14/words.ts
npx remotion render src/index.ts CompanyOSV14 out/company-os-v14.mp4
```

## Version XIII: V12 with the real product (`CompanyOSV13`, 45 s)

V12's dark opening (one email, lost in 300, lifted out on the horizon glow)
leads into the **real ZERON desktop app**. The screens are full-window
captures, in light appearance, of ZERON running against an isolated demo
backend with a demo company, Harlow & Co. The camera zooms inside the window
to the region each word names:

| Word | Screen and region |
|---|---|
| "owner", "deadline" | The task, owner and due date |
| "evidence" | Workflows, recorded result |
| "limits" | Finance Agent: "Cannot send payments" |
| "person" | Home: Needs you, waiting for administrator |
| "receipt" | Workflows, run history |
| "Nothing lost" | All tasks |

**Word timing is measured.** Timestamps come from the on-device ASR
(takeframe-asr, Parakeet; the engine is Apache-2.0) and are aligned by
`scripts/align-words.mjs`. Each sentence is anchored to its measured onset,
because the ASR runs 0.2–0.4 s early.

**The approval state is real.** The backend refused to close the Northwind
task without a human approval (`human_approval_required`), so the film shows
it waiting for a person.

**Demo stack** (never the operator's company):
- `scripts/zeron-demo-stack.sh up|env|down` runs it on port 3947, with its own
  database, logins and HSMII_HOME.
- `scripts/seed-zeron-demo.mjs` creates the demo company.
- `scripts/refresh-zeron-demo-evidence.mjs` must run right before capturing,
  because ZERON leaves its first-run screen only while model evidence is under
  15 minutes old.
- Capture ZERON in light mode (View → Appearance: Light). Background clicks
  register but only repaint after a menu command, so re-apply the appearance
  after each click.

## Version XII: one request, one continuous shot (`CompanyOSV12`, 45 s)

`src/v12/` is a new structure. The earlier versions cut from scene to scene;
V12 never cuts away from a single supplier email, and the card itself changes
as the story moves. It is one component (`CompanyOSV12.tsx`) with a keyframed
camera (`KEYS`), not a stack of scene sequences.

1. Dark: "This is one email. A supplier, asking to be paid." The email card, lit
   alone (the V7 cold open, as one object).
2. The camera pulls back into an inbox of 300 (the counter runs up). The email
   is forwarded (the subject gains "Fwd:"), copied (ghost duplicates), and
   forgotten (it drifts off into the dark).
3. The turn: the horizon glow rises (V5/V8) and the warm world arrives before
   the first word, so no sentence changes background. "With Company OS, it
   doesn't get lost."
4. The same card becomes task #482. The owner and deadline chips land on their
   words, then the agent, the evidence, and the limits you set (V11's
   capabilities, now on one object).
5. Lena K.'s panel slides in and the cursor presses Approve on "decide". The
   card and the panel both record it.
6. A receipt with the full history, and a reviewed company-memory entry.
7. Pull back: every other request moves the same way in lanes above and below,
   and "One email. One owner. Nothing lost." is held large (V10). End card.

The rules from V3–V11 apply: ink and grey type only, no grids, no cartoon props,
no empty frames, and phrases held long enough to read. The voice generator also
accepts a per-scene `lead` (the turn waits 50 frames for the light).

```bash
VOICE_STORY=src/v12/story.ts VOICE_EXPORT=V12_SCENES VOICE_PREFIX=V12 VOICE_SEGMENTS=out/company-os-v12-voice VOICE_OUT=public/company-os-v12/voiceover.wav VOICE_TIMELINE=src/v12/timeline.ts VOICE_LEAD=6 VOICE_HOLD=8 VOICE_CLOSE_HOLD=98 node --experimental-strip-types scripts/generate-company-os-v3-voice.mjs
~/.cache/kokoro-onnx/venv/bin/python scripts/generate-company-os-v7-music.py public/company-os-v12/music-raw.wav 45.1 12.17 16.83 37.13
ffmpeg -i public/company-os-v12/music-raw.wav -af loudnorm=I=-21:TP=-3:LRA=9 -ar 48000 public/company-os-v12/music.wav
npx remotion render src/index.ts CompanyOSV12 out/company-os-v12.mp4
ffmpeg -i out/company-os-v12.mp4 -c:v libx264 -crf 18 -pix_fmt yuv420p -color_range tv -movflags +faststart -c:a copy out/company-os-v12-quicktime.mp4
```

## Version XI: the synthesis cut (`CompanyOSV11`, 45 s)

`src/v11/` combines what worked in every version. It runs exactly 45.0 s (1,350 frames),
fully voiced, and presents all six responsibilities in
`docs/company-os/COMPANY_OS_START_HERE.md`, each in product on its own words:

| Time | Line | What is on screen |
|---|---|---|
| 0–7 s | Every day… Emails. Messages. Invoices. Calls. | V7's dark cold open: particle field and counters, then hard-cut channel shots |
| 7–12 s | Spread across dozens of tools, / and hundreds of conversations. | V10's held phrases: tools gather in two arcs, a smear cut, then a wall of counterparty threads |
| 12–14 s | Company OS brings it together. | typed, with a cursor |
| 14–18 s | It knows your goals, your people, and how you measure success. | **Understand the company**: a company profile (goals, people and agents, metric definitions) |
| 18–23 s | Every request becomes a task, with an owner, a history, and evidence. | **Organize the work**: V7's studio display, which fills in on each word |
| 23–29 s | Agents do the legwork, inside the limits you set. / Anything that matters waits for your approval. | **Set the boundaries** and **coordinate**: agent steps, "limits you set" chips, approval by a person |
| 29–34 s | Every result comes back with proof, and the company remembers what it learned. | **Return proof** and **improve**: a signed receipt and a reviewed memory entry |
| 34–38 s | It works with your email, calendar, files, and CRM. | connectors |
| 38–45 s | Company OS. The operating system for human and AI work. | end card |

**Rules carried over from earlier versions:**
- Ink and grey type only; colour appears only on status dots.
- No grid backgrounds, no cartoon props, no empty frames, no clipped captions.
- Phrases are held long enough to read (V10). Single words never flash at voice speed (V8).
- Soft dissolves in the warm world, hard cuts in the dark open and on the smear handoff.
- A warm base under the light world, so dissolves never dip toward black.

The voice is local Kokoro (af_heart, 0.95). The generator now accepts an
optional per-scene `hold`. The score is V7's generator with V11 cue times. Voice,
score and effects are original placeholders.

```bash
VOICE_STORY=src/v11/story.ts VOICE_EXPORT=V11_SCENES VOICE_PREFIX=V11 VOICE_SEGMENTS=out/company-os-v11-voice VOICE_OUT=public/company-os-v11/voiceover.wav VOICE_TIMELINE=src/v11/timeline.ts VOICE_LEAD=6 VOICE_HOLD=8 VOICE_CLOSE_HOLD=66 node --experimental-strip-types scripts/generate-company-os-v3-voice.mjs
~/.cache/kokoro-onnx/venv/bin/python scripts/generate-company-os-v7-music.py public/company-os-v11/music-raw.wav 45.1 6.87 12.07 38.2
ffmpeg -i public/company-os-v11/music-raw.wav -af loudnorm=I=-21:TP=-3:LRA=9 -ar 48000 public/company-os-v11/music.wav
npx remotion render src/index.ts CompanyOSV11 out/company-os-v11.mp4
ffmpeg -i out/company-os-v11.mp4 -c:v libx264 -crf 18 -pix_fmt yuv420p -color_range tv -movflags +faststart -c:a copy out/company-os-v11-quicktime.mp4
```

## Version X: V7, remade (`CompanyOSV10`)

`src/v10/` is V7 kept as it was (same script, voice, scenes, and look) with one
change: the "Across dozens of tools, and hundreds of conversations" beat is
long enough to read. In V7 the whole line lasted about 4 s and each phrase
whipped across the frame in roughly one second. In V10 the scene runs 244 frames
(8.1 s, up from 124):

- The voice is V7's, with 1.5 s of silence spliced into the natural pause after
  "tools," and 2.5 s held after the line. The line is split at that comma into
  two sentences, with times re-measured on the spliced file.
- "dozens of tools" arrives with V7's motion smear, then settles (`Settle` in
  `src/v10/kit.tsx`) and holds while twelve tool tiles gather in two arcs above
  and below it.
- It leaves with the smear as "hundreds of / conversations" arrives on two
  lines and holds over a wall of counterparty threads, with a slow push.
- The score is V7's generator re-run with its cues shifted by 4 s. The film is
  73.3 s (2,200 frames).

```bash
# voice: V7 voice + 1.5 s at 21.233 s (inside the comma pause) + 2.5 s at 23.567 s
ffmpeg -i public/company-os-v7/voiceover.wav -f lavfi -t 1.5 -i anullsrc=r=48000:cl=mono -f lavfi -t 2.5 -i anullsrc=r=48000:cl=mono -filter_complex "[0:a]atrim=0:21.233333,asetpts=N/SR/TB[a];[0:a]atrim=21.233333:23.566667,asetpts=N/SR/TB[b];[0:a]atrim=23.566667,asetpts=N/SR/TB[c];[a][1:a][b][2:a][c]concat=n=5:v=0:a=1[out]" -map "[out]" -c:a pcm_s16le public/company-os-v10/voiceover.wav
~/.cache/kokoro-onnx/venv/bin/python scripts/generate-company-os-v7-music.py public/company-os-v10/music-raw.wav 73.4 12.53 34.23 66.47
ffmpeg -i public/company-os-v10/music-raw.wav -af loudnorm=I=-21:TP=-3:LRA=9 -ar 48000 public/company-os-v10/music.wav
npx remotion render src/index.ts CompanyOSV10 out/company-os-v10.mp4
ffmpeg -i out/company-os-v10.mp4 -c:v libx264 -pix_fmt yuv420p -color_range tv -movflags +faststart -c:a copy out/company-os-v10-quicktime.mp4
```

## Version IX: V7, re-shot (`CompanyOSV9`)

`src/v9/` keeps V7's script, voiceover, music, and timing (it reads the V7
story and timeline and plays the V7 audio) and re-shoots every scene with more
finish:

- signals: a dense 3D particle sea, large counters, a live event ticker
- channels: four designed shots — a flooding inbox, a transcript crawl in
  perspective, invoices dealt onto a table, a live call with a radial waveform
- sense: a three-layer text wall with depth; a heavier "making sense"
- sifting: real mini components (email, chat, sheet, calendar, missing owner)
  at different depths, each on its word
- hundreds: the sweep over a wall of counterparties
- fragments: a 3D document stack that bursts on "quickly overwhelms"
- changes: the scattered pieces are pulled into the typing cursor
- platform: agents, people, and the shared record assemble on their words
- monitor → approve: one continuous product demo on the studio display; Lena's
  cursor clicks Approve on the word and the task updates (status, history,
  next step, receipt)
- connectors: tools wired to the hub with live pulses
- steps: three full cards with mini UI (tool toggles, approval rules, first tasks)
- a warm light flash on the cut from the dark open, and a larger end card

```bash
npx remotion render src/index.ts CompanyOSV9 out/company-os-v9.mp4
```

## Version VIII: the synthesis (`CompanyOSV8`)

`src/v8/` combines everything learned so far around the Claude launch film's
central idea: one sentence handed across textured horizon cuts, and the name
revealed on a horizon glow. It runs about 40 seconds, fully voiced:

1. Opening montage (V5 relief materials): "AI was supposed / to do / the work."
2. The problem (after the Dock launch video): "Instead, we became the
   middleman", with an AI-assistant error, ⌘C / ⌘V keycaps moving a figure
   between an email and a sheet, and a stack of tools against a rising to-do
   count
3. The turn: a line bends into the horizon — "What if the work had a home?"
4. The reveal: Company OS on the horizon glow
5. The company as an isometric diorama: desks with people and agents, task
   packets flowing to and from the central record, pastel haze
6. Four product macros timed to the voice: Owned, Assisted, Approved, Recorded
7. Closing shot: one continuous move on the horizon. Task chips from the
   diorama ride the lit rim, tilted to its curve, and speed up on "moving.",
   while "So the work keeps moving." lands word by word; the rising glow hands
   straight into the end card

Words are grouped into phrases so every montage cut holds long enough to read.
The score (`scripts/generate-company-os-v8-music.py`) puts a felt pluck on
each montage cut, drops to a drone for the turn, lands a boom on the reveal,
and grooves under the product. The voice, score, and effects are original
placeholders.

```bash
VOICE_STORY=src/v8/story.ts VOICE_EXPORT=V8_SCENES VOICE_PREFIX=V8 VOICE_SEGMENTS=out/company-os-v8-voice VOICE_OUT=public/company-os-v8/voiceover.wav VOICE_TIMELINE=src/v8/timeline.ts VOICE_LEAD=10 VOICE_HOLD=18 VOICE_CLOSE_HOLD=110 node --experimental-strip-types scripts/generate-company-os-v3-voice.mjs
npx remotion render src/index.ts CompanyOSV8 out/company-os-v8.mp4
```

## Version VII: voice-driven launch film (`CompanyOSV7`)

`src/v7/` follows the grammar of a voice-driven enterprise launch film (reference:
a Toven AI launch video). It opens cold on dark with hard cuts: a particle
field with counters, then Emails / Messages / Invoices / Calls shots (inbox
list, a monospace transcript, invoice figures, a call waveform), then "It's
making sense of all of it" over a scrolling text wall. It then turns to a warm
off-white world with soft dissolves, where the typography follows the voice:
each word appears as it is spoken and settles from grey to ink. It also uses
motion-smeared giant words ("hundreds of conversations"), fragments that
appear on the words that name them, a typed "Company OS changes that" with a
cursor, a studio display (thin bezel, aluminium stand, contact shadow, glass
glare) whose full product screen fills in on the voice — the owner chip on
"owner", history rows on "history", evidence cards on "evidence", plus a
"Next step" strip — before the camera pushes toward the evidence, an approval card, a
connector grid of generic tool icons (no brand logos), Connect / Configure /
Review steps, and a logo end card.

The narration is local Kokoro speech. Sentence times are measured; word times
inside a sentence are estimated from word length and punctuation (not forced
alignment), so an occasional word may lead or trail the voice slightly. The
score (`scripts/generate-company-os-v7-music.py`, a dark drone under the cold
open, then warm felt-piano arpeggios with a lift) and the effects are original
placeholders.

```bash
VOICE_STORY=src/v7/story.ts VOICE_EXPORT=V7_SCENES VOICE_PREFIX=V7 VOICE_SEGMENTS=out/company-os-v7-voice VOICE_OUT=public/company-os-v7/voiceover.wav VOICE_TIMELINE=src/v7/timeline.ts VOICE_LEAD=8 VOICE_HOLD=16 VOICE_CLOSE_HOLD=96 node --experimental-strip-types scripts/generate-company-os-v3-voice.mjs
~/.cache/kokoro-onnx/venv/bin/python scripts/generate-company-os-v7-music.py public/company-os-v7/music-raw.wav 69.4 12.53 30.23 62.47
ffmpeg -i public/company-os-v7/music-raw.wav -af loudnorm=I=-21:TP=-3:LRA=9 -ar 48000 public/company-os-v7/music.wav
npx remotion render src/index.ts CompanyOSV7 out/company-os-v7.mp4
```

## Version VI: agency-style launch video (`CompanyOSV6`)

`src/v6/` follows the structure and finish of agency SaaS launch videos
(reference: the Represent Studio product-launch reel and process loops): hook,
problem, reveal, features, close, with a voiceover, sound design, and a music
bed. Visual language: animated pastel mesh gradients, frosted-glass UI in depth
(`backdrop-filter`), a swarm of request cards that drifts, falls through "the
cracks", then snaps into a task board, named multiplayer cursors ("Finance
agent" and "Lena K."), pills that slide in with motion trails, bokeh tool
chips at different depths, and Instrument Serif statements beside tilted UI.
Text stays ink or white. No on-camera people are shown: there is no real
footage, and none is fabricated.

Audio has three layers, all original placeholders:

- voiceover: local Kokoro speech, generated with the shared voice script
- sound effects (`whoosh`, `click`, `pop`, `chime`, `swarm`) pinned to UI
  events with `<Sfx at=…>`
- a soft music bed under the voice

```bash
VOICE_STORY=src/v6/story.ts VOICE_EXPORT=V6_SCENES VOICE_PREFIX=V6 VOICE_SEGMENTS=out/company-os-v6-voice VOICE_OUT=public/company-os-v6/voiceover.wav VOICE_TIMELINE=src/v6/timeline.ts VOICE_HOLD=24 VOICE_CLOSE_HOLD=80 node --experimental-strip-types scripts/generate-company-os-v3-voice.mjs
~/.cache/kokoro-onnx/venv/bin/python scripts/generate-company-os-v6-sound.py 45.2
ffmpeg -i public/company-os-v6/bed.wav -af loudnorm=I=-22:TP=-3:LRA=7 -ar 48000 public/company-os-v6/bed-norm.wav && mv public/company-os-v6/bed-norm.wav public/company-os-v6/bed.wav
npx remotion render src/index.ts CompanyOSV6 out/company-os-v6.mp4
```

`scripts/generate-company-os-v3-voice.mjs` voices any story module through the
`VOICE_*` environment variables above; without them it still voices V3.

## Version V: designed launch cut (`CompanyOSV5`)

`src/v5/` is a 28-second cut at 150 BPM (12 frames per beat) with about 48
cuts. It draws on three design attitudes: warm, tactile materials and one
serif sentence (Anthropic-style); black-and-white precision with a grid and
mono labels (Vercel-style); and restrained product macros with one word each
and a floating hero (Apple-style). One motif runs through every cut: the line
that stands for the work's thread.

- Act I (18 cuts): procedurally lit relief materials (SVG `feDiffuseLighting`
  and `feSpecularLighting` over `feTurbulence`: paper, clay, linen, amber,
  copper, and others) with a curved edge, carrying "Every / piece / of work /
  starts / somewhere. … it / drifts." on a continuous push across cuts
- Act II (16 cuts): the edge flattens into the line; task, owner, agent, tools,
  approval, and receipt snap onto it in alternating black and white framings;
  "Owned. / Traced. / Kept."; tasks stream past; a white flash frame
- Act III: seven product macros with simulated depth of field (Owned, Assisted,
  Approved, Recorded, Remembered, Answered, Recovered), then a 3D hero with a
  floor reflection
- Finale: the line bends into a horizon; wordmark end card

The score at `public/company-os-v5/music.wav` is original and placeholder,
synthesized by `scripts/generate-company-os-v5-music.py` (it reuses the V4
voices) with a hit on each cut. Replace it with a licensed 150 BPM track.

```bash
~/.cache/kokoro-onnx/venv/bin/python scripts/generate-company-os-v5-music.py public/company-os-v5/music-raw.wav
ffmpeg -i public/company-os-v5/music-raw.wav -af loudnorm=I=-14:TP=-1.0:LRA=9 -ar 48000 public/company-os-v5/music.wav
npx remotion render src/index.ts CompanyOSV5 out/company-os-v5.mp4
```

## Version IV: launch film (`CompanyOSV4`)

`src/v4/` is a 50-second, music-led launch film modelled on three launch-video
references (a texture-montage teaser, a bright product explainer with dark
title slides, and a rapid feature montage). It has no voiceover; short
monochrome supers carry the story, and every cut sits on a 120 BPM grid
(15 frames per beat, 60 per bar):

- bars 0–5: procedural macro-texture cuts with a curved horizon, carrying
  "Every / company / runs on / work. / Most / of it / gets / lost.", then a
  horizon-glow title card
- bars 6–19: the product — everywhere, the problem, "Who owns this?", "Meet
  Company OS", a tilted task board with a click, agent legwork, an Approve
  button, a "Tracked by …" word roll, a pull-back grid, memory, "Just ask",
  "Anytime."
- bars 20–22: rapid feature supers over dimmed textures
- bars 23–24: end card

The soundtrack at `public/company-os-v4/music.wav` is an original placeholder
synthesized by `scripts/generate-company-os-v4-music.py` (numpy; run it with
the Kokoro venv's Python), loudness-normalized to about −14 LUFS. Replace that
file with a licensed 120 BPM track of at least 50 s to keep the cuts on the
beat. No testimonials, customer logos, or URLs are shown, because none are verified.

```bash
~/.cache/kokoro-onnx/venv/bin/python scripts/generate-company-os-v4-music.py public/company-os-v4/music-raw.wav
ffmpeg -i public/company-os-v4/music-raw.wav -af loudnorm=I=-14:TP=-1.0:LRA=9 -ar 48000 public/company-os-v4/music.wav
npx remotion render src/index.ts CompanyOSV4 out/company-os-v4.mp4
```

QuickTime copies: Remotion writes full-range `yuvj420p`, which QuickTime can
reject. Re-encode with `-pix_fmt yuv420p -vf scale=in_range=full:out_range=tv
-color_range tv -movflags +faststart` (the `*-quicktime.mp4` files in `out/`).

## Version III: plain-language film (`CompanyOSV3`)

`src/v3/` is a new ten-scene film for people who have never seen Company OS:
what it is, the problem, tasks, agents, control, record, memory, asking,
continuity, and a close. One running example (Acme Studio paying a supplier)
carries the story. It uses the Company Console's own light theme and type
(Instrument Serif display, Inter UI, Geist Mono). All text is ink or grey;
emphasis is italic serif, and colour appears only as small status dots. A
chapter bar at the top shows where the viewer is.

The narration is synthetic speech from local Kokoro-ONNX (`af_heart`, speed
0.95), not a human recording. The script lives in `src/v3/story.ts`; regenerate
the voice, the exact per-sentence timeline (`src/v3/timeline.ts`), and
`public/company-os-v3/voiceover.wav` with:

```bash
node --experimental-strip-types scripts/generate-company-os-v3-voice.mjs
npx remotion render src/index.ts CompanyOSV3 out/company-os-v3.mp4
```

Kokoro setup: a Python 3.12 venv with `kokoro-onnx` and `soundfile` at
`~/.cache/kokoro-onnx/venv`, and the release files `kokoro-v1.0.onnx` and
`voices-v1.0.bin` beside it (override the location with `KOKORO_HOME`).

## Version II: keynote cut (`CompanyOSKeynote`)

`src/keynote/` re-shoots the same nine narrated scenes in a keynote style:
Geist and Geist Mono (via `@remotion/google-fonts`, OFL), a black grid stage
with an aurora glow and film grain, word-by-word masked supers, gradient-wallpaper
browser frames, CSS-3D tilts, exploded layer views (the task card and the
architecture stack), a bento grid of core objects, a build-log turn view, a
tilted source editor with a moving spotlight, and a wordmark end card.

Camera and frame values follow the Openvid editor's defaults: 1.5× zooms eased
in-out-quart, a smoothed cursor with click ripples, tilts capped at 32°, 12px
browser corners, and an rgba(0,0,0,.55) shadow. Openvid is PolyForm
Noncommercial, so only these numbers are reused, not its code or assets. The
header mark is the Company OS mark, not any third-party logo.

```bash
COMPANY_OS_EXPLAINER_COMPOSITION=CompanyOSKeynote node --experimental-strip-types scripts/render-company-os-explainer-chunks.mjs out/company-os-keynote-video-only.mp4
ffmpeg -i out/company-os-keynote-video-only.mp4 -i out/company-os-explainer-voiceover.wav -map 0:v -map 1:a -c:v copy -c:a aac -b:a 192k -af apad -t 142.733 -movflags +faststart out/company-os-keynote.mp4
```

To mux the product cut with the existing measured narration without touching
`out/company-os-explainer.mp4`:

```bash
node --experimental-strip-types scripts/render-company-os-explainer-chunks.mjs out/company-os-explainer-product-video-only.mp4
ffmpeg -i out/company-os-explainer-product-video-only.mp4 -i out/company-os-explainer-voiceover.wav -map 0:v -map 1:a -c:v copy -c:a aac -b:a 192k -af apad -t 142.733 -movflags +faststart out/company-os-explainer-product.mp4
```

## Make a silent preview

```bash
npm run render:explainer:preview
npm run still:explainer
```

The default timeline estimates narration at 145 words per minute so the visual
edit is easy to review before a take exists. That preview has burned-in captions
and a WebVTT sidecar, but **no audio track**. `out/company-os-explainer-metadata.json`
records the timing as estimated.

## Record the human voice-over in Openvid

Read each scene from `src/companyOsExplainerStory.ts` as one conversational
take. Leave a separate WAV file for each scene so the picture can follow the
performance without speeding up the voice:

```text
out/company-os-human-voice/scene-00.wav
...
out/company-os-human-voice/scene-08.wav
```

Keep natural pauses. Use a warm, direct delivery rather than an announcer read.
Any audio format FFmpeg can read is accepted; the pipeline converts it to
48 kHz mono WAV, measures each take, and rebuilds the scene timings and caption
sidecar from those durations. Caption positions are estimated from syllables
and punctuation, so review them against the recording before release.

```bash
COMPANY_OS_VOICE_SEGMENT_DIR="$PWD/out/company-os-human-voice" npm run render:explainer
```

The resulting `out/company-os-explainer.mp4` contains an AAC narration track;
`out/company-os-explainer-voiceover.wav` is the normalized WAV sidecar. The
mix targets -14 LUFS dialogue. A genuinely human voice needs a human recording;
text edits and playback-rate changes cannot turn TTS into one.

Apple Speech can be tried as an explicitly synthetic alternative with
`npm run captions:explainer:apple`. On the production host used for this edit,
`say` returned a zero-sample file, so that path is not considered verified.

## Runway-generated narration

Runway can provide a consistent conversational synthetic voice when a human
take is unavailable. Put one MP3 per scene at
`out/company-os-runway-voice/scene-00.mp3` through `scene-08.mp3`, then render:

```bash
COMPANY_OS_VOICE_SEGMENT_DIR="$PWD/out/company-os-runway-voice" npm run render:explainer:runway
```

The pipeline converts each MP3 to WAV, measures its duration, regenerates the
timeline and captions, and records the voice source in the metadata. This is
AI-generated speech, not a human recording.

## Motion reference

The user's in-house Openvid source is at
`~/Documents/Codex/2026-07-18/i-made-a-video-recorder-somewhere/openvid` and is
licensed for noncommercial use. The Company Console `/workspace/openvid`
integration still embeds the public editor. This film adapts the in-house
presentation's layered framing, camera zooms, and annotation timing through
original Remotion scenes; it does not bundle the editor or its brand assets.

Two permissively licensed Remotion references informed the scene language:
[lifeprompt-team/remotion-scenes](https://github.com/lifeprompt-team/remotion-scenes)
(MIT) and [degueba/onda](https://github.com/degueba/onda) (MIT code; the Onda
name and logo are excluded). They are references, not bundled dependencies.

## Trace and join-plan provenance

The execution path is source-traced through:

- `web/company-console/app/api/agent-chat-reply/stream/route.ts`
- `web/company-console/app/lib/agent-chat-server.ts`
- `web/company-console/app/lib/agent-chat-stream-server.ts`
- `src/company_os/http_worker.rs`
- `src/company_os/coding_worker_runtime.rs`
- `src/company_os/trace_stream.rs`

No fresh Company OS run capture was available, so the worker sequence is labeled
as a source walkthrough rather than live telemetry. The join-order scene quotes
the real `agent_runs` to `tasks` inner join in `src/company_os/http_ops.rs` and
shows conceptual alternatives; there is no captured database `EXPLAIN` output.
PostgreSQL, not Company OS, chooses the physical plan.

## Voice research

The practical narration recommendations and the StyleTTS 2 paper summary are in
[`docs/research/2026-09-28-company-os-human-voiceover-speech-naturalness.md`](../../docs/research/2026-09-28-company-os-human-voiceover-speech-naturalness.md).
The paper's findings apply to its evaluated model and datasets; they do not
establish that any particular local voice sounds human.
