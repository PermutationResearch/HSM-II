# Edit formats, measured: hashline vs `str_replace`

`str_replace` — find an exact substring, swap it — is the edit format most agent
harnesses ship. Its correctness rests entirely on one assumption: that the old
string identifies exactly one site in the file at apply time. Nobody checks.

This is a deterministic head-to-head over real source files. No model in the
loop, no sampling noise, no API key: every number below is reproducible from
this repository.

```bash
cargo test -p hsm-hashline --test edit_format_differential -- --nocapture
```

Harness: [`crates/hsm-hashline/tests/edit_format_differential.rs`](../crates/hsm-hashline/tests/edit_format_differential.rs).
It exercises the real [`hsm-hashline`](../crates/hsm-hashline/src/lib.rs)
implementation, not a model of it.

## What is being compared

| format | locator | what it emits |
|---|---|---|
| `str_replace` (bare, first match) | the target line's text | old string + new string |
| `str_replace` (bare, strict) | same, but refuses when the old string is not unique | same |
| `str_replace` (±2 lines context) | target plus two lines either side | old block + new block |
| hashline | line number + adaptive hash anchor, behind a digest/generation/fence check | anchors + new content only |

Corpus: **70 files, 27,346 lines** of Rust from `crates/`, **558 sampled edit
targets**, spread across each file rather than clustered. Blank lines are
excluded — they are duplicated everywhere and would manufacture ambiguity no
real edit hits.

## The precondition nobody checks

| locator | unambiguous |
|---|---:|
| bare line as old string | **69.9%** |
| ±2 lines of context | 97.0% |
| line number + hash anchor | 100.0% (by construction) |

Nearly a third of real edit targets cannot be identified by their own text. Not
because of exotic code — because `}`, `    Ok(())`, a repeated `use`, and any
line that is a substring of a more-indented one all collide. `str_replace` does
not detect this; it picks the first hit and reports success.

## Outcomes

`silent wrong` means the edit applied and changed something other than the
intended line, with no error. It is the only outcome that corrupts a file
without telling anyone.

**No drift, target unique** (390 trials) — every format is correct 100% of the
time. No format is broken at the baseline.

**Target text repeats in the file** (168 trials)

| format | correct | silent wrong | rejected |
|---|---:|---:|---:|
| `str_replace` (bare, first match) | 23.8% | **76.2%** | 0.0% |
| `str_replace` (bare, strict) | 0.0% | 0.0% | 100.0% |
| `str_replace` (±2 lines context) | 92.9% | 7.1% | 0.0% |
| hashline | **100.0%** | 0.0% | 0.0% |

Strict mode is safe and useless here: it refuses every edit it could have made
correctly. Context mode is mostly right, and still corrupts 7.1% — duplicated
blocks are duplicated with their neighbours.

**A comment was appended to the target line before apply** (390 trials)

| format | correct | silent wrong | rejected |
|---|---:|---:|---:|
| `str_replace` (bare, first match) | 0.0% | **100.0%** | 0.0% |
| `str_replace` (bare, strict) | 0.0% | **100.0%** | 0.0% |
| `str_replace` (±2 lines context) | 0.0% | 0.0% | 100.0% |
| hashline | 0.0% | 0.0% | 100.0% |

Substring search is at its most dangerous when the old text *survives* inside a
changed line. Strict mode does not help: there is still exactly one match, so it
applies with full confidence to a line that no longer says what the agent read.

**The target line was rewritten before apply** (390 trials) — every format
rejects. The old string is simply gone. No winner, reported for completeness.

**A copy of the target line appeared above it before apply** (320 trials)

| format | correct | silent wrong | rejected |
|---|---:|---:|---:|
| `str_replace` (bare, first match) | 0.0% | **100.0%** | 0.0% |
| `str_replace` (bare, strict) | 0.0% | 0.0% | 100.0% |
| `str_replace` (±2 lines context) | **100.0%** | 0.0% | 0.0% |
| hashline | 0.0% | 0.0% | 100.0% |

Context mode beats hashline here. It correctly does the work; hashline refuses
it. That is the trade, stated plainly.

**An unrelated line changed before apply** (361 trials)

| format | correct | silent wrong | rejected |
|---|---:|---:|---:|
| `str_replace` (bare, first match) | 100.0% | 0.0% | 0.0% |
| `str_replace` (bare, strict) | 100.0% | 0.0% | 0.0% |
| `str_replace` (±2 lines context) | 100.0% | 0.0% | 0.0% |
| hashline | 0.0% | 0.0% | **100.0%** |

This is hashline's cost, and it is not small. The authority check is a
whole-file digest, so *any* concurrent change invalidates the request — including
changes that could not have affected the target. Every `str_replace` variant
does this work correctly and hashline refuses all of it.

In the governed integration that cost is mostly theoretical: a file lease means
there is no concurrent writer to drift the file underneath you. As a raw format
comparison with no lease, it is a real liveness penalty.

## Cost to emit

| format | mean bytes per single-line replacement | vs hashline |
|---|---:|---:|
| `str_replace` (bare) | 102.1 | +16% |
| `str_replace` (±2 lines context) | 365.7 | **+315%** |
| hashline | **88.1** | — |

Bytes, not tokens: they correlate closely for source text but are not the same
unit, and no tokenizer is vendored here. The ratio is the point.

Context is how `str_replace` buys disambiguation, and it costs 4.2× the payload
to get to 97% — still short of unambiguous. Hashline is unambiguous at 76% fewer
bytes, because the unchanged context is never retyped.

## What this establishes

Hashline is the only format here that is both **unambiguous** and **cheap**.
Context mode buys safety with tokens; hashline buys it with structure.

It is also the only one that never silently mis-applies, in any scenario. That
is asserted, not just observed: the harness fails if hashline records a single
silent-wrong outcome, and fails equally if the ambiguity scenarios stop producing
`str_replace` corruption — a benchmark that cannot detect the failure it claims
to measure is measuring nothing.

The mechanism behind that is not the anchor. Anchors are prompt-efficient
locators; a matching hash prefix on a stale file proves nothing. Safety comes
from the digest, generation, and lease-fence checks that run *before* any anchor
is consulted, and from every rejection being total — no partial mutation. See
the boundary note in [`lib.rs`](../crates/hsm-hashline/src/lib.rs).

## Limitations

Stated because a benchmark without them is advertising.

- **Single language, single repository.** Rust from `crates/`. Line-duplication
  rates drive the headline number and they will differ in Python, Go, or TS.
- **No model in the loop.** This measures what each *format* guarantees, not
  whether a model can correctly *produce* it. Published edit-format numbers
  elsewhere — omp's `str_replace` comparisons, for instance — measure the
  opposite thing: model pass-rate per format. Both matter; only one is measured
  here.
- **Synthetic drift.** The concurrent-edit scenarios are constructed, not
  sampled from real concurrent sessions.
- **Bytes are a token proxy.**
- **The corpus moves.** It is read from the working tree, so numbers shift as
  `crates/` changes. The invariants the test asserts do not.

The obvious next measurement is the one missing: a model-in-the-loop pass rate,
same corpus, same scenarios.
