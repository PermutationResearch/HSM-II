# Additional tool friction during this pass

- 2026-10-13T09:43:58Z [manual] Task-owned mock shell executables launched by shebang stalled for minutes, including a no-op script under /private/tmp; explicit /bin/bash interpretation completed immediately. Escalated read-only ps attributed exact task process groups, which were terminated. Exported Bash functions allowed the isolated packaging fixture to produce a useful red/green result without real Cargo builds.
  - Working directory: /Users/cno/hyper-stigmergic-morphogenesisII

The binding test environment initially lacked optional `websockets`. A temporary Python3.12 environment with that dependency allowed all45 harness tests to run; the global Python environment was preserved.

Round-two invocation corrections:

- Directly running the Console device-signin test omitted the existing alias loader and failed with `ERR_MODULE_NOT_FOUND: server-only`. The prescribed `--import ./scripts/register-tsconfig-paths.mjs` invocation passed all 10 selected device/interface tests. No dependency or production change was needed.
- Direct TypeScript MCP tests spawned an un-emitted `entrypoint.js` and failed three stdio tests with `Connection closed`. An isolated transpiled copy of current source plus the actual packaged quality asset passed all seven selected tests. This does not establish TypeScript semantic compilation. The first fixture-copy attempt also referenced a nonexistent asset directory; the package's copy script supplied the correct asset path.
- Several guessed paths and unquoted optional shell globs failed before reads. Use `rg --files` to discover exact paths and quote optional patterns; these failures do not establish missing product functionality.
- One new mutation-gate adversary initially targeted an identical actor predicate in an unrelated SQL function. The corrected exact-function fixture passed its focused check. The original full result (42 passed, one fixture failure) is retained; the full suite was not repeated after that test-only correction.
