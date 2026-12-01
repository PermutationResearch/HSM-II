# Hashline verification

Run the crate's unit, integration, and property tests from the repository root:

```sh
bash scripts/cargo-reliable.sh test -p hsm-hashline
```

`tests/properties.rs` uses Proptest (256 cases per property by default) through
the public API. It checks that replacing a line preserves its neighbors, appending
keeps lines separate and preserves EOF conventions, changed bytes invalidate a
snapshot, and a changed generation rejects identical bytes. Other properties
check successor lease fences, result byte limits, and request-order independence
for disjoint edits. Fabricated anchors and overlapping replacements must reject
the entire request without returning changed bytes. Generated documents
cover Unicode, LF/CRLF, and terminated/unterminated files; appended input also
covers empty files. The line-edit generators use nonempty lines without CR or LF.
Proptest shrinking and failure persistence remain enabled. Increase coverage with
`PROPTEST_CASES=4096` before the command above.

The separate Kani harness crate checks the production path validator against every
three-byte input whose middle byte is NUL. Invalid UTF-8 cannot be passed to the
`&str` API; every valid UTF-8 input in that bounded domain must be rejected.
Two additional harnesses exercise `apply_edit` with malformed operations and all
two-byte file contents: unequal arbitrary `u64` generations must return the exact
generation mismatch, and a successor fence must reject the previous holder at any
`u64` generation. Both checks must happen before content or operation validation.
An admission harness checks that empty requests and requests over the operation
budget are rejected before authority validation, for arbitrary generations and
all two-byte file contents.
The loop bound is four with unwinding assertions enabled. These proofs cover the
declared domains and authority checks within the editing protocol.

```sh
# Mount the existing Kani installation first when ~/.kani points to an external volume.
test -d "$HOME/.kani" &&
bash scripts/cargo-reliable.sh kani \
  --manifest-path crates/hsm-hashline/verification/Cargo.toml \
  --output-format terse
```

The harness uses Kani's injected proof API behind `cfg(kani)`. Its separate
workspace keeps verifier dependencies and build artifacts out of ordinary tests.
Set `HSM_CARGO_TARGET_DIR` to a directory on the mounted external volume to keep
compilation artifacts off the internal disk as well.
The directory precondition prevents Kani's automatic first-time setup when
`~/.kani` is a dangling link to an unmounted volume.
