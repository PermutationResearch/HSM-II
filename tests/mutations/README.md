# Regression mutations

Each directory is a committed proof that a regression test catches the defect it
guards. `scripts/regression-mutation-check.sh` replays them: the `check` must pass
on the clean tree, fail with `defect.patch` applied, and the patched files are
restored afterwards.

| File | Contents |
| --- | --- |
| `defect.patch` | One deliberate bug, as `git diff` output. Keep it to the line the test protects. |
| `check` | Shell commands run from the repository root that run only the guarding test. |
| `expect` | Optional extended regex the failing output must match, so a crash is not counted as a catch. |

Add one when a fix's regression test proves itself red: make the defect, save
`git diff -- <file> > defect.patch`, undo it with `git apply -R defect.patch`, and
run `bash scripts/regression-mutation-check.sh <name>`. A mutation that stops applying
after a refactor is reported as BROKEN; regenerate it against the new code.
