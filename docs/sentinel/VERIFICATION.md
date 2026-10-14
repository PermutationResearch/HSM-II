# Sentinel preparation verification — 2026-10-08

Local source changes were applied to Company OS, `/Users/cno/sentinel-website`, and `/Users/cno/sentinel-docs`. No deployment, customer outreach, or paid pilot was performed. External source originals are retained under `originals/`; the overlay manifest records source revisions and applied content hashes.

## Passed

- Console native reputation behavior tests: 4/4. Includes missing/invalid/failed evidence, maturity/confidence routing, raw score thresholds, authenticated endpoint configuration, and missing-key refusal. The missing-evidence regression was observed failing with the old ready behavior before restoring the fix.
- Console product surface contracts: 35/35. Timeout assertions are structural; no live upstream timeout probe was run.
- Console TypeScript check: `npx tsc --noEmit --pretty false`, exit 0.
- Scoped hook wrapper: merge conflict, case conflict, large-file checks, Rust formatting, and console oxlint passed. Gitleaks staged-diff hook passed; it does not establish a secret scan of unstaged files. YAML, TOML, JSON, Ruff, and shellcheck hooks skipped because the named files did not match their scopes.
- Scoped red-squigglies guard passed, including TypeScript safety.
- Shared-tree doctor: 0 fatal, 0 warning.
- Scoped diff whitespace check passed.
- Website JavaScript syntax and fragment links passed. Browser checked `http://127.0.0.1:8098/`, the evidence explanation tab, the infrastructure FAQ, and the built documentation landing page at `/docs/`. Screenshot: `preview.jpg`.
- Documentation generator syntax and isolated link-export behavior checks passed. The original generator reproduced the relative-link failure. Export links now resolve to canonical documentation routes, and generated public Markdown is excluded from source-page scanning while dead-link checking remains enabled.
- Final VitePress documentation build passed after the export fix and inclusion of all 14 documentation pages in the Markdown bundle (15.15 s). A theme image path warning remains: `/docs/0E53F9E5-1691-4803-8B32-98D068DB1AA6.PNG` was deferred to runtime resolution.

## Not verified

- Rust compilation and tests. First `cargo-reliable.sh check --lib` refused with `570380 KiB free is below 1572864 KiB`. After space recovered, the default sccache invocation failed with `Operation not permitted`. The retry with the cache wrapper disabled waited over four minutes on another session's build lock and was terminated (exit 143). No shared build was interrupted. New Rust tests therefore have no execution or red-before-fix proof yet.
- Standalone API server, tenant isolation, feedback authorization/replay protection, score quality, load, billing, recovery, and production deployment. Its saved project path `/Users/cno/reputation-api` is missing.
- Live end-to-end verified outcome → accepted receipt → reputation update → explained recommendation.
- Dedicated Cloudflare integration. Positioning describes complementary responsibilities, not certified interoperability.

## Next executable checks

1. Locate the current API checkout and deployment owner.
2. When the shared Rust build lock is free, run `RUSTC_WRAPPER= CARGO_BUILD_RUSTC_WRAPPER= bash scripts/cargo-reliable.sh check --lib`, then `bash scripts/cargo-reliable.sh test --lib company_os::reputation` with adequate disk headroom. Prove the new regression tests fail without their fixes.
3. Validate the authenticated consumer and verified-outcome contracts against the actual server, including malformed acceptance responses, retry/idempotency, outage, cold start, and explicit enforcement flags.
4. Complete the pilot/security/support gates in `README.md` before publication or customer onboarding.
