# Function recovery

Can an agent predict one output and still miss the function? The original three small
native programs test wrapping, saturation and piecewise arithmetic. Each accepts
an integer from 0 through 255. Changing the seed changes constants within the
same three families.

The [0x90 benchmark](https://github.com/0x90sh/benchmark) inspired the attempt
comparison. [0x90's field report](https://0x90.sh/threads/part-1-reverse-engineering-is-solved-my-journey-of-defeating-frontier-ai.68/)
motivated separating a correct answer from a general rule. The optional
[Zword CLI](https://github.com/sai2fast/zword) adds inferred pseudocode to
an otherwise identical packet of disassembly and verified file bytes.

## Prompt optimization and unseen tasks

The [50-function factorial benchmark](FACTORS.md) crosses Zword, input
normalization, executable repair, GEPA and autoresearch. It also measures a
blind retry and an equal-proposal search control.

See [GEPA and autoresearch](AUTORESEARCH.md) for the local, fixed-budget
search and the paired evaluation on ten new function families.

## zerolang pilot: hand-written machine code

Every other suite here recovers C that Clang compiled. The pilot replaces the
compiler with four hand-written x86-64 routines from
[zerolang](https://github.com/vercel-labs/zerolang) (`crc32`, `adler32`,
`fnv1a_64`, `hash64_fast`; copied unchanged into `zerolang/`, see its
`NOTICE.md`). Each `probe(x)` calls one routine on the bytes
`[x & 255, x >> 8]` with a seeded third argument, over inputs 0 through 4095.
The builder assembles the exact bytes into a dylib, so no compiler chooses an
instruction. It runs the dylib (under Rosetta on Apple silicon). It then
requires agreement among the native outputs, an independent Python
implementation, zerolang's public tests and a reference answer written in the
rule language. That reference is also the `control-exact.json` answer.

```sh
python3 zerolang.py pilot --seed 20261221 --zword zword
python3 benchmark.py score pilot pilot/control-exact.json --label exact
```

Give `pilot/plain-1.txt` and `pilot/assisted-1.txt` to two fresh agents and
score their answers as in the hard suite (`paired.py pilot agent`). The four
algorithms are well known and their constants identify them, so the pilot
tests whether pseudocode still helps on code without compiler idioms. It does
not test unfamiliar functions.

`--set handwritten` swaps in four original routines written by hand in
assembly for this bench (`handwritten.py`, bytes in `handwritten/`). Each is
built around something unusual: a nibble lookup table packed into a 64-bit
constant, a carry flag that steers a second state through `sbb`, a three-state
machine walking each byte's bits, and a rotate by the `bsr` position of a
folded 128-bit `mul`. The build also checks each routine against its Python
version on buffers of lengths 0, 1, 3, 8, 9 and 23, so the Python versions
describe the whole routine and not only two-byte inputs.

```sh
python3 zerolang.py handwritten --set handwritten --seed 20261221 --zword zword
```

Because outputs are 64-bit, pilot cases let
intermediate values reach 2**128 and shifts reach 64. That allows one full
64 x 64-bit product and a `(1 << 64) - 1` mask. The hard suite keeps 2**96
and shifts 0..63. Each case stores its limits as `bits` and `shift`.

### Results, 21 December 2026

Seed 20261221, Zword 0.2.3, macOS arm64 with Rosetta. Agents ran as Claude Code
subagents on the `opus` and `haiku` aliases. Each run gave one
fresh agent one packet, one optional inline calculation and one submission.
Scores count rules correct on all 4,096 inputs.

| Model | Set         | Runs per condition | Assembly only | With Zword |
| ----- | ----------- | -----------------: | ------------- | ---------- |
| Opus  | zerolang    |                  1 | 4/4           | 4/4        |
| Opus  | handwritten |                  1 | 4/4           | 4/4        |
| Haiku | zerolang    |                  2 | 4/4, 4/4      | 4/4, 4/4   |
| Haiku | handwritten |                  2 | 0/4, 4/4      | 4/4, 4/4   |

- Zword's pseudocode changed no score. Every run predicted all four query
  outputs. Each model recovered all eight routines from the assembly alone.
- The 0/4 was a formatting slip, not a misreading. That Haiku run used an
  undefined variable `seed` in all four rules. With `seed` defined, all four
  match every input.
- Pseudocode lengthens the packet. Haiku runs with Zword used about 3–4k more
  tokens (about 101–108k against 97–106k) and on the zerolang set took 6–12 s
  longer. These totals include each agent's fixed starting context.
- Under the original 2**96 limit, Opus wrote correct hash rules for both 64-bit
  routines in both conditions, and the scorer rejected them. That led to the
  per-case limits above. The Opus zerolang row re-scores those answers under
  2**128. Opus also had one citation slip with Zword, giving a neighbouring
  row's offset.

The pilot's conclusion: at 66 to 133 bytes, neither model needs a decompiler,
so these routines cannot show whether Zword helps. Separating the conditions
would need much longer routines, or a different task, such as locating and
explaining a behaviour in a stripped binary with thousands of functions.

## Hard benchmark

The hard suite compiles 16 original functions for unsigned inputs 0 through 4095. The builder runs each function on every input and rejects any disagreement
with an independently written arithmetic rule. Each condition receives the same
assembly, addresses, bytes and query. Assisted packets add Zword's status and
inferred C. The agent never has to execute the compiled library.

| Probes | Main difficulty                                                                               |
| ------ | --------------------------------------------------------------------------------------------- |
| 01–04  | Signed rounding, saturation, ties and conditional pricing                                     |
| 05–08  | Loop limits, carry, truncation and changing rates                                             |
| 09–12  | Reflections, early exit, hysteresis and rolling state                                         |
| 13–16  | Three prior procedures composed with intermediate rounding, threshold conditions and a median |

The fourth batch extends the first twelve. It raises the syntax allowance
from 700 to 1,400 nodes for both conditions. It reuses the earlier arithmetic
families, so do not interpret the 16 scores as independent statistical trials.
The hard build uses Clang flags to keep loops scalar and rolled. The verified
platform is macOS arm64.

### Collect a fresh pair

Run from this directory. The hard build needs Python 3.10+, Clang, objdump and
a Zword CLI path for the assisted group. Choose an unused output directory.

```sh
python3 benchmark.py build trial --hard --seed 20261221 --zword zword
python3 -B -m unittest discover -v
```

Give each of eight fresh agents only one of the files named
`trial/{plain,assisted}-{1,2,3,4}.txt`. Each file is self-contained.
Save the returned four-answer JSON object beside its packet, replacing
`.txt` with `.answer.json`. The agent protocol allows one optional inline
Python calculation, no other sources and one submission. Use separate
sessions for the two conditions. The operator controls access and timing.
Only the participant text files are intended for agents. The aggregate
JSON files supply packet identifiers for scoring.

```sh
python3 paired.py trial agent
python3 benchmark.py report trial trial/agent-*-score.json > trial/report.html
```

For the optional calculator-free repeat, give packet 4 in each condition to
a fresh agent without a calculation tool. Save the responses as
`trial/static-plain.answer.json` and `trial/static-assisted.answer.json`.
The static denominator is four. Predictions, citations and complete recovery
are independent. Missing fields receive no credit. A rule that fails to
parse or run is invalid and has no behavioral counterexample. A valid rule
that fails even once gets a match count and first failing input.

### Local model and diagnostic

With Ollama already serving `qwen2.5:1.5b` locally, these two optional
commands request one response per function and condition. They record the
prompts, responses, settings and durations. They reuse existing response files.
Start a new directory to repeat inference. The first command uses a structured
JSON response with a 1,400-token generation cap. Plain runs first on odd probe
numbers and assisted first on even numbers. The second command reverses that
order. It offers four distinct output values from the same compiled function
and balances the correct letter across positions. It measures selection only.
Expected accuracy under uniform guessing is 4/16. Neither command installs
models or calls a hosted inference API.

```sh
python3 local_model.py trial
python3 choice.py trial
```

### Replay all saved attempts offline

Use these commands on a full run with the agent, static and local tracks.
The folder in the downloadable archive is named `trial`. Skip any missing
track on a partial run. The comparison CSV has one row per assigned case
and condition. Raw files stay intact during rescoring.

```sh
python3 paired.py trial agent static local
python3 choice.py trial --replay
python3 benchmark.py report trial trial/agent-*-score.json trial/static-*-score.json trial/local-*-score.json --choices trial/choice.csv > trial/report.html
```

The hard rules interpreter walks an allowlisted syntax tree. It never executes
submitted text as Python. Every input gets fresh variable state. See the text
packets for the full grammar. File citations establish byte identity only.
Timings include local model loading and possible queueing, so avoid speed
comparisons. The agents were given different tool access from the small
local model. Interpret differences within each pair.

## Try the original controls

From this directory, use Python 3.10+, a native C compiler named `cc` and
`objdump`. Tested on macOS arm64 with Apple Clang and LLVM objdump 21.
No Python packages, network, model credentials or MCP setup are needed.

```sh
python3 -B test_benchmark.py
python3 benchmark.py build run --seed 42
python3 benchmark.py score run run/control-partial.json --label "Partial control" > run/partial.json
python3 benchmark.py score run run/control-exact.json --label "Exact control" > run/exact.json
python3 benchmark.py report run run/partial.json run/exact.json > run/report.html
```

Open the generated HTML file locally. Select an attempt and probe, then
move the input slider. The partial control gets all three predictions right
and all three rules wrong. The exact control must match all 768 outputs.
Use a fresh directory for each build.

## Compare two agents

```sh
python3 benchmark.py build paired --seed 731 --zword zword
```

Pass the path to the CLI if it is not on PATH. Version 0.2.3 was tested.
The builder compiles and loads only the generated arithmetic functions,
records their outputs, checks the instruction bytes in each library and
checks the binary ID returned by Zword. Temporary libraries are discarded.

1. Give one fresh session only `paired/plain.json` and a second only
   `paired/assisted.json`. Ask each to return the filled response object
   as JSON. Keep the project, grader, controls, reports and other answers
   out of both contexts. Use the same model, budget and instructions.
2. Save each returned object as `plain-response.json` or
   `assisted-response.json` in `paired/`. Preserve the packet ID. Record
   measured elapsed time and cost with optional `--seconds` and `--usd`.
3. Score and compare the attempts.

```sh
python3 benchmark.py score paired paired/plain-response.json --label "Agent · plain" > paired/plain-score.json
python3 benchmark.py score paired paired/assisted-response.json --label "Agent · assisted" > paired/assisted-score.json
python3 benchmark.py report paired paired/plain-score.json paired/assisted-score.json > paired/report.html
```

## Reading scores

- **Predictions** count correct integer answers at the requested inputs.
- **Recovered** counts rules that agree with the compiled function on
  every input. The grader interprets a small arithmetic grammar without
  running submitted code. Invalid rules receive zero matches. Missing
  answers remain in the denominator. A match establishes behavior on this
  domain only. It cannot establish identical source code or reasoning.
- **Citations** count exact instruction offsets and hex bytes in the given
  probe. Inspect the highlighted row to judge whether it supports the rule.

Packets identify the evidence shown to each session. This local harness
relies on the operator for session isolation and timing. It has no model
proxy, container isolation or anti-tamper enforcement. Report files contain
the answer data and pseudocode, including for plain attempts when available.
Keep them private until both attempts finish.

A single pair on three toy functions is a smoke test. To compare systems,
repeat on fresh seeds, record the compiler and tools, and report paired
results, including failures and abstentions. Treat ties at full marks as
a reason to test a wider range of functions before drawing conclusions.
