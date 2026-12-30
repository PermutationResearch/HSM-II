# rewind

A debugger for Blood programs that goes backwards. It records every line a
program runs and every value that changes, then lets you step through that
recording in both directions. Nothing runs again while you step. The idea is
the [omniscient debugger](https://omniscientdebugger.github.io).

    rewind record --dir tools/checkout -- ls      build a package for recording and run `checkout ls`
    rewind play                                   step through it

    rewind record --dir DIR --only apply -- ...   only functions or files with "apply" in the name
    rewind record --dir DIR --all -- ...          Blood's own library too
    rewind record --dir DIR --max 1024 -- ...     up to 1024 MB; then the program goes on unrecorded
    rewind play FILE --steps "end,caller,who at"  the same as text, for scripts and agents

    blood build -o rewind

## Keys and commands

| Key     | Command         | Goes to                                                                 |
| ------- | --------------- | ----------------------------------------------------------------------- |
| `→` `←` | `step`, `back`  | the next or previous line that ran, in any function                     |
| `↓` `↑` | `next`, `prev`  | the same, but over calls                                                |
| `o` `c` | `out`, `caller` | after this call ends; where it was made                                 |
| `g` `G` | `start`, `end`  | the first and last line; after a crash, `end` is the crash              |
| `w`     | `who NAME`      | the line that gave a variable its value                                 |
| `h`     | `history NAME`  | every value it had (this one moves nowhere)                             |
| `:`     | any command     | also `goto N`, `line [FILE:]N`, `line- N`, `call FUNCTION`, `show NAME` |

To find the cause of a crash: `G`, `c` until you see the wrong value, then `w`
and its name.

## How it works

`rewind record` runs `blood build --dev --symbols` with itself in place of
`clang`. Blood hands `clang` its program as LLVM IR, a text. `ir.blood` reads
that text and its debug records, and adds a call before each line. Then the real
`clang` compiles it. `recorder.blood` holds the C those calls go to: it writes
a line's number, and each variable in view that is different from last time.

Nothing in the package changes, and Blood itself is not patched. The build is
kept in `~/.cache/rewind`, a few hundred megabytes for a large package; it can
be deleted at any time.

## Limits

- It records dev builds. Release builds move and merge lines.
- It costs time in proportion to the lines that run. Measured on an M-series
  Mac: `checkout diff --patch` over 60 changed files took 0.21 s, not 0.13 s,
  for 12,000 steps. A bare loop of 1.2 million steps took 0.56 s, not 0.01 s,
  and wrote 90 MB.
- Lists show their first 16 items and texts their first 120 letters.
- Values that are freed show as `(freed or moved)`. Those freed all at once
  with an arena are not tracked, and may show what is in that memory later.
- Blood 0.0.23, which these tools use, does not describe tuples, nor what a
  variant of an enum holds: you see `(…)` and `.Circle(…)`. 0.0.26 describes
  tuples. Names of variants are read from the source, if it is still there.
- The source shown is the file as it is now. Record again after an edit.
- A child process is not recorded. Tasks are, each with its own calls.
- Tested on macOS (arm64). The code has a Linux side that has never been run.
- A package that needs files made by its own build script (`microvm`,
  `durable-js`) needs that script run first.

## Tests

    blood test && blood build -o rewind && python3 test_rewind.py
