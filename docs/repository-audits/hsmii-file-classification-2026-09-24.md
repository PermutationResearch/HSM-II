# HSMII file classification — 2026-09-24

This is a file-level inventory of the repository's **5,821 tracked and visible untracked files** at the audit snapshot. The [complete CSV](hsmii-file-classification-2026-09-24.csv) gives every path a file kind, classification, confidence, and basis. The [separate-area CSV](hsmii-separate-from-company-os-harness-2026-09-24.csv) extracts the 1,442 files in areas outside the Company OS harness and its identified product/runtime dependencies.

## Boundary used

“Company OS harness” means the live AgentChat execution and evaluation path: the Console AgentChat routes, `hsm_console` worker path, the Python `scripts/meta-harness` lane, the canonical `scripts/company-os-harness.sh` profile, and the AgentChat/Claude harness drivers. A file can be related to Company OS without being harness code. The repository's canonical product path includes the ledger, API, Console, packaging, migrations, and authored company packs; those receive a separate class.

| Class | Files | Interpretation |
| --- | ---: | --- |
| `company_os_harness_direct` | 139 | Harness drivers, routes, worker/eval modules, scripts, configurations, and docs |
| `company_os_product_non_harness` | 2,754 | Company OS product, ledger, Console, device, tests, packs, and docs outside the narrow harness |
| `shared_runtime_dependency` | 293 | Turn runtime, API contract, execution services, and other shared crates used by Company OS |
| `shared_or_legacy_dependency` | 138 | Older root modules directly referenced by Company OS source |
| `separate_hsm_eval_research` | 149 | Native HSM evaluation, benchmarks, research, and external harness experiments |
| `separate_hsm_legacy_runtime` | 273 | Noncanonical HSM binaries/modules and the older web application |
| `separate_agent_skills_tooling` | 903 | Agent skill catalogs, templates, and auxiliary agent tooling |
| `other_ui_site_or_demo` | 117 | Marketing site, demos, and noncanonical UI shells |
| `repository_crosscutting` | 605 | Root manifests, governance, shared docs, generic scripts, and tests whose ownership crosses areas |
| `generated_or_run_artifact` | 350 | Visible run output, local logs, and packaged Console output |
| `vendor_or_media_asset` | 100 | Vendored source or standalone root media assets |

The four `separate_*` / `other_ui_site_or_demo` classes are extracted into the separate-area CSV. “Separate” means outside the **canonical Company OS harness source boundary**. It does **not** certify that a file is unused, safe to delete, or unreachable through transitive imports. The `company_os_product_non_harness` class is outside the harness but remains part of Company OS.

## Verification of likely separate areas

- `docs/company-os/CANONICAL_PRODUCT_PATH.md` names `src/bin/hsm_console.rs`, `src/company_os/`, `migrations/`, `web/company-console/`, and the one-command launcher as the canonical product path. It explicitly labels the old top-level `web/` application, `src/main.rs`, and `web_interface/viz/` as legacy or retired, and the Electron `web/company-console-desktop/` shell as noncanonical.
- `docs/EVAL_AND_META_HARNESS.md` distinguishes the Rust `hsm_meta_harness` / `hsm-eval` lane from the Python `scripts/meta-harness` lane that exercises live Company OS AgentChat. Thus `src/eval/`, most native benchmark binaries, and `external_integrations/auto-harness-*` are classified as a separate eval/research area even where a benchmark measures Company OS behavior.
- `scripts/company-os-harness.sh` sources `scripts/lib/company-os-unified-harness.sh` and invokes `scripts/meta-harness/meta_harness.py`; `services/agent-chat-harness/README.md` says its HTTP driver calls the Console AgentChat stream route. These are direct harness evidence.
- A source-reference scan of `src/company_os/` found direct `crate::harness`, `crate::llm`, `crate::personal`, `crate::paperclip`, `crate::tools`, and other root-module references. These families are labeled shared/legacy dependencies rather than independent code. Company OS crates also depend on `hsm-api-contract` through their Cargo manifests.
- `docs/company-os/PRODUCT_SPINE.json` records Paperclip, hypergraph/stigmergy, evals, and legacy binaries as optional or legacy subsystems with reference constraints. Some remain compiled or transitively reachable. The separate-area label is an ownership/classification judgment, not proof of runtime isolation.
- `skills/`, `.claude/skills/`, `.agents/skills/`, and related catalogs are authored agent content/tooling rather than the harness implementation. Some skill files can be inputs to company packs or runtime skill discovery, so the classification does not imply irrelevance to every Company OS workflow.

## Scope and confidence

The inventory was built from `git ls-files` plus `git ls-files --others --exclude-standard`. It includes 5,599 tracked files and 222 pre-existing visible untracked files. The three audit output files themselves are excluded from the snapshot. Ignored dependency/build caches and files outside this checkout are not enumerated; the checkout is approximately 26 GB, so this is a source/worktree inventory rather than a physical disk inventory.

Classification is by repository path, known entrypoint, source-reference checks, and selected file-content signals. **It is not a line-by-line review of all 5,821 files.** The CSV records `low` confidence for 489 paths, mostly generic docs, scripts, fixtures, and templates. Those are not evidence for moving or deleting anything. `high` and `medium` labels are also area-level classifications rather than guarantees that every file is called by a current runtime.

## Checks run

- Compared the file inventory with the canonical product and eval/harness documents and inspected the Company OS harness launcher and AgentChat driver README.
- Searched source references from `src/company_os/` and Cargo dependencies for seemingly separate shared modules.
- Ran `node scripts/shared-tree-doctor.mjs --attribute`: **0 fatal, 0 warning**.
- No build, test suite, live stack, or deletion check was run; only audit files were added.

The working tree already contained many unrelated edits and untracked files. This audit did not alter them.
