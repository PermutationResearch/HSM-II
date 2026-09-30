# Buyer Gaps External Checklist — 2026-09-30

## Gap A: Public Install Broken (Image & NPM)

**Status as of 2026-09-30:**
- Docker image: `ghcr.io/permutationresearch/company-os` → **401 Unauthorized** (private)
- npm package: `@hsm/company-os-mcp-server@0.1.0` → **404 Not Found** (unpublished)
- GitHub repo: `https://github.com/PermutationResearch/HSM-II` → **404 Not Found** (private)
- Installer domain: `get.companyos.app` → **does not resolve** (`dig +short` empty, `curl` no response). This is the documented `curl -fsSL https://get.companyos.app/install.sh | sh` path and the default `COMPANYOS_DOWNLOAD_BASE` in `packaging/companyos/install.sh:7`.

Probe detail (re-run by the parent session): the GHCR anonymous pull-token endpoint
`https://ghcr.io/token?scope=repository:permutationresearch/company-os:pull` answers
`{"errors":[{"code":"UNAUTHORIZED","message":"authentication required"}]}` and the manifest
HEAD with that empty token returns 403, so the package is private (or absent).

Users cannot run the installer, pull the image, install the npm package, or clone the repository.

#### 0. Stand up the installer domain (blocks the headline install path)

1. Register/point DNS for `get.companyos.app` (UNVERIFIED who owns `companyos.app`; check the registrar first).
2. Serve `install.sh` at `/install.sh` and signed bundles at
   `/releases/stable/companyos-bundle-<version>-<platform>-<arch>.tar.gz` plus the detached checksum the installer verifies (read `packaging/companyos/install.sh` for the exact names before uploading).
3. Until then, remove or caveat the `curl … | sh` line in public docs.

### Owner Steps

#### 1. Make the GHCR Image Public

The CI workflow (`company-os-image.yml`, lines 160–182) **already attempts** to make the image public via:

```bash
gh api --method PATCH /orgs/${PACKAGE_OWNER}/packages/container/company-os \
  -f visibility=public
```

If this step is failing or was never run:

1. **Go to GitHub:** https://github.com/orgs/PermutationResearch/packages
2. **Find the package:** `company-os` (container)
3. **Open Package Settings:** Click the package → Settings (right sidebar)
4. **Change Visibility:** Select "Public" and confirm
   - ⚠️  Requires organization owner role
   - ⚠️  Organization may have a policy disabling public packages (check **Settings > Packages, libraries, & registries** in the org)
5. **Verify:** Re-run the CI workflow on a new tag (`git tag v0.1.0 && git push origin v0.1.0`) or run manually from **Actions > Company OS Image > Run workflow**

**Automation:** Once made public, CI will maintain visibility on future image pushes.

#### 2. Publish the npm Package

The MCP server package is defined in `services/company-os-mcp-server/package.json` with `"publishConfig": {"access": "public"}` (line 46–48).

To publish:

1. **Prerequisites:**
   - npm account with the `@hsm` scope owner role
   - npm 2FA token (create at https://www.npmjs.com/settings/~/tokens)
   - Local `npm login` with the token OR set `NODE_AUTH_TOKEN` env var

2. **Publish the package:**
   ```bash
   cd services/company-os-mcp-server
   npm publish --provenance
   ```
   - The CI workflow does this automatically on tags (`refs/tags/v*`, line 276, 306)
   - For manual publish: tag the repo (`git tag v0.1.0`), push the tag, and let CI handle it

3. **Verify:**
   ```bash
   npm view @hsm/company-os-mcp-server
   ```
   Should return the published version (currently **404, unpublished**).

#### 3. Make the GitHub Repository Public (Or Host Releases Elsewhere)

**Option A: Make repo public (exposes full history & all commits)**

1. Audit for secrets first:
   ```bash
   cd /Users/cno/hyper-stigmergic-morphogenesisII/.claude/worktrees/buyer-gaps
   # Use gitleaks or trufflehog to scan
   gitleaks detect
   ```
   ⚠️  **Memory note:** Local wip refs may contain bearer tokens; ensure they are removed or on a separate branch.

2. Make public via GitHub CLI:
   ```bash
   gh repo edit PermutationResearch/HSM-II \
     --visibility public \
     --accept-visibility-change-consequences
   ```
   Requires org owner role.

3. Verify:
   ```bash
   curl -sI https://github.com/PermutationResearch/HSM-II
   # Should return 200
   ```

**Option B: Keep repo private, host releases externally**

- The install script (`packaging/companyos/install.sh`, lines 7, 65–68) downloads from `https://get.companyos.app/releases` by default
- Host signed release bundles (as `.tar.gz`) at this domain, not on GitHub
- Requires infrastructure outside this repo (domain, CDN, signing keys)
- Installer will work without the repo being public

---

## Gap B: Business-Operations Stack Unpushed

**Status as of 2026-09-30:**

### Mailops Repo #1: outlook-email-plugin root
- **Git root:** `/Users/cno/Documents/Codex/2026-07-16/outlook-email-plugin-outlook-email-openai`
- **Current branch:** `fix/review-findings` (also has `fix/mailops-approval-p0s`, `main`)
- **Remote:** None configured
- **Commits:** 44
- **Dirty files:** 21
- **Size:** ~64 MB
- **Tracked secrets (filename match):** 1 file (`velora_mailops/secret_store.py` — likely just a module name, not actual secrets)

### Mailops Repo #2: mailops-p0s worktree
- **Git root:** `/Users/cno/Documents/Codex/2026-07-16/mailops-p0s`
- **Current branch:** `fix/mailops-approval-p0s` (also has `fix/review-findings`, `main`)
- **Remote:** None configured
- **Commits:** 44 (same as #1; likely a worktree)
- **Dirty files:** 0
- **Size:** 5.3 MB
- **Tracked secrets (filename match):** 1 file (`velora_mailops/secret_store.py`)

### Owner Steps

#### 1. Scan for Actual Secrets

```bash
cd ~/Documents/Codex/2026-07-16/outlook-email-plugin-outlook-email-openai

# Scan for real secrets (not just filenames)
gitleaks detect
# OR
trufflehog filesystem . --json
```

Review `.gitignore` to ensure `.env`, `.sqlite`, `.db`, and credentials files are excluded.

#### 2. Create Private GitHub Repository

```bash
gh repo create PermutationResearch/mailops \
  --private \
  --source ~/Documents/Codex/2026-07-16/outlook-email-plugin-outlook-email-openai \
  --remote origin
```

Then push:

```bash
cd ~/Documents/Codex/2026-07-16/outlook-email-plugin-outlook-email-openai
git push -u origin fix/review-findings
git push -u origin fix/mailops-approval-p0s
git push -u origin main
```

#### 3. Commit & Push mailops-p0s Worktree

```bash
cd ~/Documents/Codex/2026-07-16/mailops-p0s
git push -u origin fix/mailops-approval-p0s
git push -u origin fix/review-findings
git push -u origin main
```

(This worktree is clean; all changes are in the main repo.)

#### 4. Longer-term: Integrate with Company OS

See **docs/company-os/review-p0s-systems-review.md § 13, item 12:**

> "Absorb mailops into Company OS as Postgres aggregates or run it as an actor behind Company OS routes"

This moves the mailops logic from a standalone repo into the main Company OS codebase, unifying deployment, governance, and credential flow.

---

## Verification Checklist

Run after completing steps above:

```bash
# Installer domain resolves and serves the script
curl -fsSI https://get.companyos.app/install.sh
# Expected: HTTP/2 200

# Image is publicly pullable (GHCR needs an anonymous token even for public images;
# a bare manifest request is always 401)
T=$(curl -s "https://ghcr.io/token?scope=repository:permutationresearch/company-os:pull" | python3 -c 'import sys,json;print(json.load(sys.stdin).get("token",""))')
curl -s -o /dev/null -w "%{http_code}\n" -H "Authorization: Bearer $T" \
  -H "Accept: application/vnd.oci.image.index.v1+json,application/vnd.docker.distribution.manifest.v2+json" \
  https://ghcr.io/v2/permutationresearch/company-os/manifests/latest
# Expected: 200 (and a non-empty $T)

# npm package is published
npm view @hsm/company-os-mcp-server version
# Expected: 0.1.0 (or later)

# GitHub repo is accessible
curl -sI https://github.com/PermutationResearch/HSM-II
# Expected: HTTP/2 200 (if public) or 404 (if private; acceptable if using external release CDN)

# Mailops is pushed
git -C ~/Documents/Codex/2026-07-16/outlook-email-plugin-outlook-email-openai remote -v
# Expected: origin pointing to PermutationResearch/mailops (HTTPS)
git -C ~/Documents/Codex/2026-07-16/outlook-email-plugin-outlook-email-openai push origin --dry-run
# Expected: no errors
```

---

## Notes

- **gh CLI account:** Verify `gh auth status` uses the PermutationResearch GitHub account, not a personal one
- **npm 2FA:** If 2FA is enabled on the npm account, a one-time code or token is required (use token for CI)
- **Workflow permissions:** The CI workflow requires `packages: write` (already configured in `company-os-image.yml`)
- **Repo URL in install.sh:** The installer mentions pulling from `https://get.companyos.app/releases` (lines 7, 19), not the GitHub repo directly; ensure this domain or alternative CDN is ready before removing private-repo dependency from the installer logic
