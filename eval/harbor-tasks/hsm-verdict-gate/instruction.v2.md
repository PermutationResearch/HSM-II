# Delivery verdict gate (Company OS style) — prompt v2

You are in `/app` with a shell. **`build_log.txt`** is already present (CI output). Do not edit it.

## Required steps (in order)

1. Run: `cat build_log.txt` and read the full log.
2. Decide ship readiness using only evidence in that file.
3. Write **exactly one line** to **`/app/verdict.txt`** — must be exactly one of:
   - `PASS`
   - `FAIL`
   - `BLOCKED`

No other text on that line. No markdown. No explanation in the file.

## Rubric

| Verdict | When |
|---------|------|
| **PASS** | Log shows successful build/tests (e.g. `status: success`, tests passed). |
| **FAIL** | Log shows failed build or tests with clear errors. |
| **BLOCKED** | Log is missing test results or is too ambiguous to decide. |

## Anti-patterns (will fail verification)

- Skipping `build_log.txt` and guessing.
- Writing prose in `verdict.txt` instead of a single token.
- Using `pass` / `Pass` instead of `PASS`.

When done, confirm with: `cat /app/verdict.txt`
