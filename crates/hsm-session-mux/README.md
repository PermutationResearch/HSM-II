# Session transcript properties

Run the session's unit and property tests from the repository root:

```sh
PROPTEST_CASES=1024 bash scripts/cargo-reliable.sh test -p hsm-session-mux
```

The public API properties generate arbitrary byte chunks, byte budgets, attachment
points, and fanout capacities. They check three transcript guarantees:

- Replay contains the longest suffix fitting the byte budget, while preserving
  the newest chunk even when it alone exceeds the budget. Evicted counts account
  for the rest of the history.
- Replay followed by live events reproduces every chunk exactly once when the
  viewer stays within the fanout capacity.
- A lagging viewer receives explicit gaps accounting for every missing sequence
  number, followed by the surviving chunks and a closing event.

Empty chunks, empty sessions, zero capacities, and oversized chunks are included.
Tests drop their producers and await the complete event stream; they spawn no
background tasks. These generated sequential schedules do not establish behavior
under concurrent publisher or attachment interleavings. Proptest runs 256 cases
per property by default and shrinks failures; `PROPTEST_CASES` increases that count.
