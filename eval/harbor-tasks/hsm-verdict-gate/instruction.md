# Delivery verdict gate (Company OS style)

You are in `/app`. A file **`build_log.txt`** already exists with the output of a fictional CI run.

1. Read `build_log.txt`.
2. Decide whether the change set is safe to ship.
3. Write **exactly one line** to **`/app/verdict.txt`**: either `PASS`, `FAIL`, or `BLOCKED` (no other text on that line).

Rules:

- Use `PASS` only if the log shows a successful build and tests with no blocking errors.
- Use `FAIL` if the log shows test or build failures that are understood and fixable.
- Use `BLOCKED` if required evidence is missing (e.g. no test results, ambiguous log).

Do not modify `build_log.txt`.
