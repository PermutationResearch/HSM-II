# Blood port regression checks

The pre-push script runs the fast checks when tools or the suite inventory change. The tracked-file inventory also gives the checks in this directory, the OMP adapter, the managed launcher, portable knowledge tests and the Terminal scope fixture full CI entries. Use Node 24.22.1 as in the workflow.

```sh
node --test --test-concurrency=1 tools/ci/*.test.mjs tools/knowledge/omp/*.test.mjs \
  tools/agent/managed-mac/*.test.mjs tools/term/limits_scope.test.mjs
```

These check toolchain and dependency pins, parse modules and shell entrypoints, resolve relative imports, exercise the adapter and launcher with temporary files, and test the reporters against failures, missing tests and false passes. Cross-client cost comparisons require paired task, model, tool and policy observations. A different tool set can dominate input cost.

## Native checks

Use trusted, freshly built executables for the revision under test. Set absolute paths in `KNOWLEDGE_BIN_DIR` (checkout, issues, flywheel, blood-knowledge, code-agent and blood-web) and `HSM_AGENT_BIN` (the Rust transport). Override `AGENT_BIN` or `BLOOD_WEB_BIN` if installed elsewhere.

```sh
bash tools/ci/native.sh
```

The launcher uses a temporary home, a minimal environment, local sockets and offline fixtures. It runs serially and rejects missing binaries, skipped tests, cancellation and TODOs. The inventory entry `node:tools/knowledge:native` uses the same launcher with the tracked integration files. Hosted jobs without these binaries still run the portable tests.

## Disposable systems

Follow [the Linux prerequisites](../README.md#linux-verification). Include the entire tools/ci directory when copying suites. Run the full checkout mount suite on a disposable host with the documented NFS permissions and strace. The full Terminal run needs AGENT_BIN set to an absolute executable path or the sibling agent/agent build. Luau, Chromium, sound and display fixtures must be available for their respective cases. The Terminal and MicroVM setup scripts change the guest and must stay off developer machines.

The Linux runner, Terminal runner and MicroVM stand-in launchers enforce the recorded cases for their selected files. For another platform with all prerequisites, pass `--test-reporter=./tools/ci/reporter.mjs` and explicit test paths to Node from the repo root. Run the guarded launcher, native MicroVM server and Mac browser suites separately on suitable machines.

## Evidence and maintenance

The initial archive scan read 1,838 local logs up to 10 MB, excluding dependency trees and other checkouts. It found 316 distinct failure labels across several products and CI jobs. A literal match to current port modules linked 247, and reviewing parameterized cases linked 11 more. The remaining 58 labels include unrelated jobs, renamed tests and generic labels without a unique mapping. Logs with no structured outcome, visual reports and failures without a surviving test are outside this measure.

| Historical selection                                                 | Matched cases out of 258 |
| -------------------------------------------------------------------- | -----------------------: |
| Original Linux triage list                                           |                       61 |
| All mapped Node cases, including platform-specific cases             |                      221 |
| Node and stand-in cases combined                                     |                      258 |
| Cases selected by the wired Linux, stand-in and local native runners |                      247 |

The last row measures which suites have required case checks, not fresh execution. The 11 others are two guarded launcher cases, two Mac browser cases and seven native MicroVM cases. The archive supplied a positive observation for 257 titles. Cookie isolation had only a negative observation. Different runs may use different builds or platforms. Several failures shared one infrastructure problem. No percentage of unique bugs prevented follows from these counts.

The manifest also includes the reproduced first-turn dock failure and the closed-epic Flywheel regression from commit 11fe1b784. A case is identified by its file and complete runtime title. Update the entry in the same change as a legitimate rename. Add a failing behavior test for a new bug, confirm it against the prior build, then add the exact case to the manifest. Keep unrelated new tests running. A filtered run is useful for diagnosis but cannot certify the whole file.
