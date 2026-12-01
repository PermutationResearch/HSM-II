# Run capability verification

The property suite checks the public APIs for signed capability grants and host
identity proofs. It generates timestamps across the complete `i64` input domain
to exercise lifetime validation, active verification at clock boundaries, nonce binding, host-proof freshness,
and child-grant budget and tool ceilings. Child grants must not inherit desktop
authority or permission to create further children.

```sh
bash scripts/cargo-reliable.sh test -p company-os-run-capability --locked
PROPTEST_CASES=4096 bash scripts/cargo-reliable.sh test \
  -p company-os-run-capability --test properties --locked
```

`tests/properties.proptest-regressions` retains the seeds from the three
timestamp overflow failures found by these properties. The arithmetic oracle
uses `i128` so it can judge the complete `i64` input domain independently of
the production overflow checks.

The corresponding mutations remove each guard independently. Run them after
the production file has been committed and the checkout is clean for that file:

```sh
bash scripts/regression-mutation-check.sh \
  run-capability-issue-lifetime-overflow \
  run-capability-verify-lifetime-overflow \
  run-capability-clock-skew-overflow
```

Each mutation must produce its expected arithmetic overflow failure; restoring
the guard must restore the passing test. The initial red/green proofs were run
against an isolated copy to preserve other sessions' edits in the shared tree.
