# Preflight — Zeron key-file launch failure (2026-08-17)

Goal: identify and fix the macOS `-50` error triggered by clicking a Zeron key-file entry, with a regression check for the corrected launch/open contract.

Risk 1: the error may be produced by macOS Launch Services rather than Zeron -> trace the click handler and exact path/URL passed to the OS before changing UI behavior.
Risk 2: the nested Zeron checkout contains shared uncommitted work -> inspect only relevant files and use additive, focused edits.
Risk 3: the current disk is nearly full -> prefer targeted static/unit checks and report any verification blocked by `No space left on device`.

Abort if: fixing the issue requires deleting user files, changing unrelated launch policy, or overwriting another session's overlapping edits.
