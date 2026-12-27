#!/usr/bin/env bash
# Prove that what is COMMITTED compiles — not what happens to be in the working tree.
#
# Why this exists (bead hsm-nc6j): every agent builds from a checkout carrying
# uncommitted work, and a dirty tree compiles for reasons that are not in git. So a
# commit can reference a callee, a module, or a symbol that exists only on someone's
# disk, and every local build still passes. Observed on this repo:
#
#   - 44a8e2b committed a caller with a new argument while the matching signature
#     change stayed uncommitted; HEAD did not compile and two further commits
#     stacked on top before anyone noticed (hsm-head-does-not-compile-arity-igeo).
#   - review_intelligence.rs called tool_catalog::require_governed_principal_read_only_tx,
#     which had zero definitions in the tree.
#   - Two files were committed as syntactically invalid Rust by a partial stage
#     (hsm-nojj) — lines landed inside a macro argument list and inside a struct
#     literal.
#
# The check is deliberately blunt: extract the commit into a clean directory and
# build it there. Nothing from the working tree can leak in.
#
#   scripts/check-committed-tree-compiles.sh            # HEAD
#   scripts/check-committed-tree-compiles.sh --index    # what you are about to commit
#   scripts/check-committed-tree-compiles.sh <rev>
#
# Fast filter first: `rustc --emit=metadata` per changed .rs file catches the
# syntactically-invalid case in seconds with no dependency graph. Then the real
# `cargo check`, with debug info off so a dedicated target dir costs ~1 GB rather
# than ~14 GB — isolation has to be cheap or people share a target dir and get
# stale cross-tree artifacts instead.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

REV="HEAD"
USE_INDEX=0
case "${1:-}" in
  --index) USE_INDEX=1 ;;
  "") ;;
  *) REV="$1" ;;
esac

if [[ "${HSM_LINK_COMMITTED_CONSOLE:-}" == 1 ]]; then
  WORK="$(bash "$ROOT/scripts/ci-committed-source.sh")"
else
  WORK="$(mktemp -d "${TMPDIR:-/tmp}/committed-tree-XXXXXX")"
fi
TARGET="${HSM_COMMITTED_TREE_TARGET_DIR:-$WORK/target}"
cleanup() { rm -rf "$WORK"; }
trap cleanup EXIT

if [[ "$USE_INDEX" == "1" ]]; then
  TREE="$(git write-tree)"
  LABEL="the staged index"
else
  TREE="$(git rev-parse "$REV^{tree}")"
  LABEL="$REV ($(git rev-parse --short "$REV"))"
fi

echo "==> extracting $LABEL into a clean tree"
git archive "$TREE" | tar -x -C "$WORK"

# ── Fast filter: parse every committed .rs on its own ────────────────────────
# Catches invalid text without resolving a single dependency. A file that does
# not parse in isolation never parses in the build either, so failing here saves
# the several minutes a cargo check would take to reach the same verdict.
echo "==> parsing committed Rust sources"
SYNTAX_FAILURES=0
while IFS= read -r f; do
  [[ -f "$WORK/$f" ]] || continue
  if ! out="$(rustc --edition 2021 --crate-type lib --emit=metadata -o /dev/null "$WORK/$f" 2>&1)"; then
    # Attribute only to the file that actually holds the bad token. Parsing a
    # parent transitively loads its `mod` children, so a broken child otherwise
    # gets reported against every ancestor (mod.rs, lib.rs) and inflates the
    # count while pointing at innocent files.
    own="$(grep -A 1 -E "^error: (expected|unexpected|mismatched closing|this file contains an unclosed)" <<<"$out" \
           | grep -E "^\s+--> " | grep -cF "$WORK/$f:" || true)"
    if [[ "${own:-0}" -gt 0 ]]; then
      echo "SYNTAX ERROR in committed $f:"
      grep -B 1 -E "^\s+--> $WORK/$f:" <<<"$out" \
        | grep -E "^error: (expected|unexpected|mismatched closing|this file contains an unclosed)" \
        | head -3 | sed 's/^/    /'
      SYNTAX_FAILURES=$((SYNTAX_FAILURES + 1))
    fi
  fi
done < <(if [[ "$USE_INDEX" == "1" ]]; then git diff --cached --name-only -- '*.rs'; else git diff --name-only "$REV^" "$REV" -- '*.rs'; fi | grep -vE '(^|/)(lib|mod|main|build)\.rs$')

if [[ "$SYNTAX_FAILURES" -gt 0 ]]; then
  echo
  echo "FAIL: $SYNTAX_FAILURES committed file(s) are not valid Rust."
  echo "      This is the signature of a partial stage (git add -p, hash-object)"
  echo "      that captured a file mid-edit. Recommit them from correct content."
  exit 1
fi
echo "    all committed sources parse"

# ── The real check ───────────────────────────────────────────────────────────
echo "==> cargo check --workspace --all-targets on the extracted tree (this is the slow part)"
if ! ( cd "$WORK" && CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_TARGET_DIR="$TARGET" \
         cargo check --workspace --all-targets --locked --quiet ); then
  echo
  echo "FAIL: $LABEL does NOT compile from committed content."
  echo "      Your working tree may build — that proves nothing, because it supplies"
  echo "      symbols that are not in git. Usual causes:"
  echo "        * a caller committed without its callee"
  echo "        * a module file left untracked (git status --porcelain | grep '^??')"
  echo "        * a signature change staged without every call site"
  exit 1
fi

# ── The test binary, which --lib alone never builds ──────────────────────────
# `--lib` compiles without cfg(test), so every #[cfg(test)] initializer, fixture
# and helper is invisible to it. That gap is not theoretical: this tree passed
# `cargo check --lib` while `cargo test --lib` failed with four E0063s — struct
# fields had landed while the test-only initializers constructing them had not.
# Consequence, and the reason this stage exists: every "N passed, M failed"
# verdict recorded against the repo during that window was necessarily measured
# on somebody's working copy, because committed code could not produce a test
# binary at all. A suite that cannot build is indistinguishable from a suite
# nobody ran.
#
# --no-run compiles the test binary and stops; running it needs a database and
# belongs to the suites, not to this gate.
# The explicit [profile.test] debug setting overrides the dev profile.
# Match dependency codegen to the console build without changing assertions.
echo "==> compiling the committed test binary (cargo test --lib --no-run)"
if ! ( cd "$WORK" && CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_TARGET_DIR="$TARGET" \
         CARGO_PROFILE_TEST_DEBUG=0 cargo test --lib --no-run --locked --quiet ); then
  echo
  echo "FAIL: $LABEL compiles, but its TEST binary does not build from committed content."
  echo "      The production code is fine; the cfg(test) side is half-landed. Usual cause:"
  echo "        * a struct gained a field and a test-only initializer was left uncommitted"
  echo "      Until this is green, no test result measured here describes committed code."
  exit 1
fi

if [[ "${HSM_LINK_COMMITTED_CONSOLE:-}" == 1 ]]; then
  echo "==> linking the startup gate console with the checked workspace dependencies"
  ( cd "$WORK" && CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_TARGET_DIR="$TARGET" \
      cargo build --locked --bin hsm_console --quiet )
fi

echo
echo "OK: $LABEL compiles as a Cargo workspace from committed content, tests included."
exit 0
