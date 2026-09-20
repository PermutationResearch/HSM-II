# npm Supply-Chain Audit — Malicious Package Analysis

> **Archival evidence.** This audit describes the 2026-09-17 host and worktree state, not the current dependency or security status. Regenerate it before using it for a live decision.

**Date:** 2026-09-17
**Scope:** main working tree of `hyper-stigmergic-morphogenesisII` (worktree clones under `.claude/worktrees/` and `.codex-worktrees/` excluded — they carry the same manifests), plus global npm / npx-cache packages on this host.
**Verdict:** **No malicious npm package found** in any lockfile, any installed `node_modules` tree, or the global install. Three provenance / hygiene findings and one CVE backlog are listed below.

## What was analysed

| Surface | Count |
|---|---|
| Lockfiles (18 `package-lock.json`, 2 `bun.lock`; 2 more are legitimately empty) | 20 |
| Lockfile entries / unique `name@version` / unique names | 3,469 / 2,338 / 1,666 |
| Installed `node_modules` trees (13 roots, ~4.5 GB) | 5,394 `package.json` roots scanned |
| Global npm + npx-cache top-level packages | 122 |

## Detection methods (each validated against a known positive before trusting a "0")

1. **Curated IOC list** — 329 exact `name@version` pairs across 202 packages from documented campaigns (event-stream 2018, ua-parser-js 2021, colors/node-ipc protestware 2022, @solana/web3.js 2024, eslint-config-prettier/Scavenger 2025-07, nx s1ngularity 2025-08, qix chalk/debug clipper 2025-09-08, Shai-Hulud v1 2025-09-15, Shai-Hulud v2 2025-11-24, axios/plain-crypto-js 2026-03-31), 14 scope-wide watchlists, 43 known typosquat names. Validation: injected `chalk@5.6.1`, `@ctrl/tinycolor@4.1.2`, `@posthog/cli`, `crossenv` → all 4 flagged.
2. **`npm audit` / `bun audit`** on all 18 non-empty lockfiles (GitHub Advisory DB incl. malware advisories) — 0 malware advisories; 159 ordinary CVE advisories (see backlog).
3. **OSV.dev batch query** for all 2,338 unique `name@version` + the 8 extraneous installed packages + 122 global/npx packages — **0 `MAL-*` entries**. Validation: `chalk@5.6.1` → `MAL-2025-46969`, `@ctrl/tinycolor@4.1.1` → `MAL-2025-47141`.
4. **Lockfile provenance** — 3,208/3,208 npm-lock entries resolve to `https://registry.npmjs.org` with an integrity hash; only non-registry entries are the two `@frankensqlite/*` workspace links. No `.npmrc`/`.yarnrc`/`bunfig.toml` registry overrides in the repo; `~/.npmrc` holds only `prefix=`, no auth token.
5. **Installed-tree forensics** (Python scanner, 8 workers): install-time lifecycle hooks, worm IOC files (Shai-Hulud v1 `bundle.js` by SHA-256, v2 `setup_bun.js`/`bun_environment.js`, nx root `telemetry.js`, Scavenger `node-gyp.dll`, dropped workflow files), obfuscation/exfil/credential-harvest signatures, extraneous packages vs lockfile, native binaries, post-install file modification. Validation: synthetic package with `preinstall` + `setup_bun.js` + obfuscated exfil code scored 40 with all expected signals.
6. **Typosquat / confusable scan** — edit-distance ≤ 2 against ~170 popular names; scope review with registry age / maintainers / weekly downloads for 21 unfamiliar scopes.
7. **Host IOCs** — shell rc files (nx `sudo shutdown` append), `/tmp/inventory.txt`, repo `.github/workflows` names and exfil patterns, Shai-Hulud dropped JSON files, `NPM_TOKEN`/`GH_TOKEN` env presence.

## Results

### Malicious packages: none
- 0 curated-IOC hits, 0 malware advisories (`npm audit`, `bun audit`), 0 OSV `MAL-*` entries.
- Lockfiles carry the **post-incident** releases of the qix-campaign packages (chalk 5.6.2, debug 4.4.3, ansi-regex 6.2.2, ansi-styles 6.2.3, strip-ansi 7.2.0, supports-color 10.2.2, is-arrayish 0.3.4, simple-swizzle 0.2.4) — consistent with having been bumped past the compromised versions.
- Only 4 `bundle.js` files exist (Next's compiled Babel, d3-shape's "bundle" curve, oniguruma-parser dist); none match Shai-Hulud hashes. No `setup_bun.js`, `bun_environment.js`, root `telemetry.js`, `node-gyp.dll`, or worm-named workflows anywhere.
- **12 install-time hooks** total across all trees, all reviewed: esbuild `install.js` (×4 versions; only falls back to `registry.npmjs.org`), `workerd install.js` (same), `node-gyp-build` (bufferutil, utf-8-validate, keccak), protobufjs postinstall, `@google/genai` preinstall (literal `echo`), `@reown/appkit` version check (local FS only), `@ax-llm/ax` postinstall (copies bundled `SKILL.md` files into the installing project's `.claude/skills/` — local FS only, no network/exec; the 13 resulting files are git-tracked in `services/claude-harness/.claude/skills/`).
- 0 code files modified after their package's install time in any tree.
- Typosquat near-misses (`color`, `crypt`, `gaxios`, `preact`, `remotion`) are all distinct legitimate packages. `@earendil-works/pi-*` is the genuine successor scope of `@mariozechner/pi-*` (same maintainers `badlogic`/`mitsuhiko`; old scope's last publish = new scope's creation, 2026-05-07).
- Heuristic top scorers (pino, playwright-core, next, vite, @cloudflare/vitest-pool-workers, wallet SDKs) all resolved to benign context: test fixtures, docs, trusted-origin allowlists containing `ngrok`, inlined package.json in bundles, address lists in crypto libs.
- Host: no rc-file tampering, no `/tmp/inventory.txt`, no dropped worm files, no tokens in env, npx cache holds only `chrome-devtools-mcp`, `@playwright/mcp`, `@upstash/context7-mcp`.

### Finding 1 — Company OS harness defaults to an **unpublished** Claude Code build (provenance)
- `external/claude-code-from-npm/package/` is `@anthropic-ai/claude-code@2.1.88`, untracked (`.gitignore:190`), fetched 2026-03-31 13:19 via `npm pack` (`scripts/extract_claude_code_from_npm.sh`, `VER` default `2.1.88`).
- The registry still lists a publish time for 2.1.88 (2026-03-30) but it is **absent from `versions`**; tarball and attestation URLs return 404. It is the only pulled release in 2.1.80–2.1.95. Nothing external can re-verify it now.
- `scripts/company-os-up.sh:581-586` sets `HSM_CLAUDE_CLI_PATH` to that `cli.js` whenever the file exists, and `services/claude-harness/src/runner.ts:657-666` executes it with `node`. The globally installed CLI is 2.1.220 — 132 releases newer.
- Local tarball hash for the record: `sha512-ukMtYZCi0I7cD3rt89rnXy20D/Zvk0Gj/SW60xYfz17zTslLz+VuhXw/KPb+2ndp3/ATadJdyNEqdKQlcNk7nQ==` (`anthropic-ai-claude-code-2.1.88.tgz`, 31,196,633 bytes).
- Not malware. Risk is stale + unverifiable code in the agent execution path. **Recommendation:** pin the harness to the maintained global install (set `HSM_CLAUDE_CLI_PATH` explicitly or drop the auto-default), or re-vendor a currently published version and record its `dist.integrity` in the repo.

### Finding 2 — Lockfile drift in `website-clones/robinhoodtrenches-clone` (hygiene)
- 8 installed packages are not in the committed `package-lock.json` (mtime Sep 13 22:07) but are in the hidden `node_modules/.package-lock.json` (Sep 14 15:46): `playwright`/`playwright-core` 1.62.1→1.63.0, `@coinbase/cdp-sdk` 1.55.0→1.56.0, `@tanstack/react-virtual` 3.14.12→3.14.13, `@tanstack/virtual-core` 3.17.10→3.17.11, `axios` 1.16.0→1.20.0 (+ its `https-proxy-agent@5.0.1`, `agent-base@6.0.2`).
- All resolve to `registry.npmjs.org` with integrity, OSV-clean; installed `axios@1.20.0` integrity equals the registry's `latest` `dist.integrity`; `https-proxy-agent` has been a declared axios dependency since 1.16.1 (2026-05-13) — a stable edge, not an injected one.
- **Recommendation:** run `npm ci` or commit the refreshed lockfile so lockfile-based audits cover what is actually installed (this is the concurrent Codex session's directory — coordinate before touching).

### Finding 3 — Global packages with elevated trust exposure (informational)
- `@xai-official/grok@1.0.30` — `postinstall` unpacks a bundled platform binary into `~/.grok/bin`; no network in the script; maintainer `xai-security`, no `repository` field, ~48k downloads/week. Binary itself not auditable statically here.
- `@zvec/zvec-grep@0.2.1` — created 2026-06-30, ~3k downloads/week (lowest-adoption package on the host); behaviour matches its purpose (HuggingFace model download, Alibaba DashScope embeddings, spawns ripgrep and its own daemon) and it reads `CLAUDE_CONFIG_DIR`/`CODEX_HOME`/`CURSOR_CONFIG_DIR` to register itself as an MCP server. Legitimate per static review; low adoption is the residual risk.
- `@ax-llm/ax` (in `services/claude-harness`) — an npm postinstall that writes `SKILL.md` files into `.claude/skills/` is a prompt-injection channel if that package were ever compromised. Consider `ignore-scripts` for that project or pinning with `AX_SKIP_SKILL_INSTALL=1` since the skills are already committed.

### Secondary — CVE backlog (not malware; from `npm audit`/`bun audit`, all have fixes)
Critical: `next` (RCE, middleware auth bypass) in `web/`; `remotion` ≤4.0.409 (RCE, arbitrary file write) in `web/remotion-company-console-ad`; `tar` ≤7.5.20 (DoS) in `web/company-console-desktop`; `vitest` 4.0.x (arbitrary file read/exec when UI server listens) in `external/company-os-desktop/apps/gpuix`.
High: `electron` ≤41.10.2, `app-builder-lib`/`builder-util-runtime` (electron-updater token leak), `@xmldom/xmldom`, `extract-zip`, `form-data`, `js-yaml`, `tmp`, `brace-expansion`, `ip-address` in the desktop tree; `fast-uri` 3.1.0–3.1.5 in `services/company-os-mcp-server`, `services/executor`, remotion ad; `hono` ≤4.13.4 in `services/executor`; `undici`, `nanoid`, `sharp` in the edge tree; `postcss`, `browserslist`, `ws`, `axios` ≤1.17.0 in others.
Clean lockfiles: `web/company-console`, `web/company-console/ui`, `docs-site`, `services/company-os-attune`, `services/vendor-cli-shim`.

## Not done / limits
- Static review only; no dynamic sandboxing of install hooks or binaries (`@xai-official/grok` binary, `.node` addons).
- The curated IOC list is from training knowledge (cutoff May 2026); OSV/GHSA cover the gap to today.
- Worktree clones and `~/.bun/install/global` (empty) were not separately scanned.
- Audit scripts live in the session scratchpad (`inventory.py`, `ioc_match.py`, `forensics.py`, `run_audits.sh`) and were not promoted into `scripts/`.
