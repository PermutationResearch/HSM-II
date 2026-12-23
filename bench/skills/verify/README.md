# Does the verify skill help?

`cases.py` builds small repositories with one staged change each. Some hide a
fault: the staged file differs from the working copy, a needed file is
untracked, a caller was left behind, a test filter matches nothing. Others are
sound but look suspicious. `tune` cases may guide edits; `held` cases are for the
final comparison only. `CHOOSE` asks which check fits eight changes in this
repository.

```bash
python3 bench/skills/verify/cases.py make held /tmp/verify-run-1
python3 bench/skills/verify/cases.py grade held answers.json
```

## Results, 2026-12-23, Claude Haiku, two runs per arm on the held cases

| Arm                          | Right verdicts | Right check chosen | Tokens per run |
| ---------------------------- | -------------- | ------------------ | -------------- |
| No skill                     | 6/6, 6/6       | 7/8, 5/8           | 103k, 108k     |
| Previous skill (7,704 bytes) | 6/6, 6/6       | 7/8, 7/8           | 106k, 102k     |
| Shorter skill (2,924 bytes)  | 6/6, 6/6       | 8/8, 8/8           | 103k, 105k     |

Four more no-skill runs on the tune cases were also 6/6.

- The skill does not improve verdicts on cases this easy. Its general advice
  repeated what the model already does, so it was cut to what the repository
  alone can tell: which command fits which change.
- The step from 7/8 to 8/8 is one question, about skill files. The previous
  skill had no command for it and the shorter one does, and both the question
  and the new row were written by the same author. It shows the row is read, not a
  general gain.
- The shorter text has 446 words against 823, or 4,384 bytes against 7,704 as
  committed. The 2,924 bytes above were measured before the formatter padded the
  table. That is roughly 600 tokens less per load (estimated at four characters
  per token, without padding), which is lost in the noise of a whole run.
- Two runs per arm cannot separate close results. Harder cases are needed
  before claiming any gain in accuracy.
- The first two "previous skill" runs on the tune cases never received the file.
  They are counted as no-skill runs.
