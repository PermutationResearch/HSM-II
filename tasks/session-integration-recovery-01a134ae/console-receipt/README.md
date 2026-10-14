# Console production artifact compatibility

`console-build-subsection.json` supplies only the Console member of the phase2 app receipt. It is not a successful backend/full-app build receipt.

The preserved actual Next 16.4.0 webpack build exited 0 in 116.22 seconds. Its original log and metrics were copied byte-for-byte from the hash-pinned USB persistence receipt into `historical-inputs/`. No new Next build ran during this recovery.

All 1,088 tracked Console files match the persisted historical source fingerprint. That fingerprint was captured after the successful build and smoke; no build-start source hash or complete repository build-start Git tree was recorded. The `source_tree` field therefore binds only the exact Console source projection to recovered tree `12d8121078becb24ecff92632f782b558e871ed6`. It does not claim the complete later repository tree was built. Console subtree `bbe1c687a313e70b8e821d6c63c4e9ff775aded1` is identical in that tree, canonical commit `87fe357078e4dde637c627cb5c3c8f1c936a1227`, and phase2 tree `08add2336ec3ce235467d72e91d5f596dfca4605`.

The historical fingerprint includes 33 external OpenUI integration files. Thirty match; the three differences are the backend trampoline entry, its generated server compiler, and its test. Console uses the unchanged direct compiler/form-values modules. Rust embeds the changed server compiler in `src/company_os/surfaces/openui.rs`; its current successful backend compilation must be proved independently. The preserved Next server output and Console app source contain no reference to that trampoline entry/bundle.

The current production BUILD_ID, build manifest, and prerender manifest are regular files whose hashes match the persisted original output fingerprint. Archive identity relies on the preserved archive receipt and Root's 46,355-entry restoration verification; this task did not reread/hash the entire archive.

For portable publication, the source projection may instead bind to durable canonical commit `87fe357078e4dde637c627cb5c3c8f1c936a1227`, provided the same Console subtree and fingerprint checks remain. A package that omits unreachable historical Git tree objects must not leave a reader requiring the unavailable `12d812` object.

No source, index, runtime artifact, database, or operating service changed in this task. No Node/Cargo build or database probe ran. The Console subsection satisfies the phase2 reader's Console checks; the actual backend receipt and fresh/upgrade application checks remain Root's responsibility.
