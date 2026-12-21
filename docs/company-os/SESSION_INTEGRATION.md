# Integrating work from different sessions

Use `node scripts/company-os-integrate.mjs` to assemble a reviewable candidate
and test its database before touching a shared installation.

Git combines files. It does not combine an already-running binary, its embedded
migrations, database history, environment, service versions, and UI contracts.
Those inputs must agree. An agent finishing its own patch proves only part of
that agreement. The migration provenance guard already documents the incident
where one session migrated the shared database and other binaries stopped
starting (`crates/company-os-core/src/migration_provenance.rs`).

## The workflow

1. Each session commits only its owned change, using
   `bash scripts/check-before-commit.sh` and the normal commit hooks. Include
   its migration, callers, and behavior tests in the same delivery. Supply the
   commit IDs and dependency order to the integrating session.
2. The integrating session chooses an explicit baseline and ordered commits.
   Prepare combines them in a separate checkout, leaving the shared working
   files, Git index, branches, and database untouched.
3. Verify replays the complete candidate on a fresh temporary database and
   replays the baseline followed by new migrations on a second database. Build
   checks run once; runtime checks run on both databases. Every gate records its
   outcome and log in a receipt tied to the candidate's Git tree.
4. Review the candidate and receipt. Commit it through its normal hooks, run
   the repository pre-push checks, and use the existing release process to
   publish and promote it. This command does not deploy or bypass publication
   checks. The tested tree must match the committed tree before promotion.

## Inspect the current situation

```bash
node scripts/company-os-integrate.mjs doctor
node scripts/shared-tree-doctor.mjs --attribute
```

Doctor reports changed paths, untracked migrations, numeric version collisions,
and migration differences from the locally cached `origin/main`. It does not
connect to a database or fetch remote refs. Refresh remote refs separately when
choosing the baseline; cached refs are not proof of current remote publication.

## Prepare selected work

From the source repository, replace the example commit IDs with the session
commits you intend to combine, in dependency order:

```bash
node scripts/company-os-integrate.mjs prepare \
  --base origin/main \
  --pick FIRST_COMMIT \
  --pick SECOND_COMMIT \
  --out ~/CompanyOS/integration-candidates/reviewed-session
```

`--pick` selects exactly one single-parent commit, not an entire branch history.
Include prerequisite commits explicitly. To verify an already-combined commit,
use it as `--base` without picks. For an upgrade proof, prefer the actual previous
release as baseline and pick the changes made since that release.

Keep the candidate, source patch, checks and verification receipts in a persistent
folder outside disposable checkouts. The October 13 integration lost its temporary
candidate during a Mac restart; exact source recovery required saved deliveries and
tool records. Build caches are replaceable and must not be the only copy of source
or verification evidence. Temporary PostgreSQL clusters remain disposable and are
owned and removed by the verifier.

The output directory must be new and outside the source checkout. It contains
`checkout/` and `candidate.json`. The combined changes remain staged for review;
prepare creates no commits. It copies repository objects without hardlinks and
never sweeps up uncommitted source edits. It preserves conflicting candidates
and refuses existing output directories. Fix the source change and prepare a
new candidate after a conflict or failed migration-history check.

Published/baseline migrations are immutable. Changed, deleted, or renamed
baseline migrations, duplicate numeric versions (including leading-zero aliases),
and new versions older than the baseline head block preparation. Use a new
forward migration. Do not renumber a migration already applied to shared state.

## Verify the database

Install local PostgreSQL 16+ tools and pgvector compatible with that installation.
`HSM_TEST_PG_BIN` can name the directory containing `initdb`, `pg_ctl`, `psql`,
and `createdb`. On this Mac the default is
`/opt/homebrew/opt/postgresql@16/bin`.

```bash
node scripts/company-os-integrate.mjs verify \
  --candidate ~/CompanyOS/integration-candidates/reviewed-session --schema-only
```

The runner creates its own local PostgreSQL cluster with generated credentials,
uses the existing role bootstrap, and writes SQLx-compatible migration ledger
rows with SHA-384 checksums. Migrations run as the migration principal. It stops
and removes its cluster after success or failure; candidate files, receipts, and
redacted logs remain. It never accepts an existing database URL. Sandboxed
execution may require approval for PostgreSQL shared memory and local listeners.

`schema_verified` means database replay passed. It does not mean the application
was built, that production data was rehearsed, or that every user flow works.
The upgrade database contains rows created by baseline migrations; it is not a
copy of operating data. Add runtime fixtures for important data transitions.

## Verify the combined application

Use a JSON file containing executable argument arrays, with at least one build
check and one runtime check. Start from
`config/company-os-integration-checks.example.json`, and tailor it to the
changed feature. Install candidate dependencies first, in its checkout;
initialize pinned submodules when the chosen checks need them. Then run:

```bash
node scripts/company-os-integrate.mjs verify \
  --candidate ~/CompanyOS/integration-candidates/reviewed-session \
  --checks config/company-os-integration-checks.example.json
```

The example checks the Rust library and console types, then the database-backed
sacred loops. Add a check that exercises the actual changed flow through its
public interface. A passed caller-supplied check means that check passed; it
does not certify unrelated features.

Checks run in the candidate checkout with all five database lane URLs targeting
the temporary cluster. Ambient database URLs, application tokens, and secret
environment variables are not inherited. Checkout dotenv loading is disabled.
The unpublished-migration allowlist is scoped to this private cluster; production
publication rules are unchanged. Checks must preserve tracked source and index
contents, use the supplied targets, and own and join any services they start.
API and UI URLs/ports are assigned separately from the default shared stack;
checks needing HTTP must start the candidate services on these supplied ports.
Default libpq connections use the runtime LOGIN, never the cluster administrator.
They must not intentionally load operating credentials or target shared services.

`verification.json` records the baseline, selected commits, source tree, supplied
checks, every executed gate, and one of `failed`, `schema_verified`, or
`integration_verified`. Missing build/runtime checks cannot produce
`integration_verified`. This is integration evidence, not authorization to
promote. Keep the candidate and receipt until the same tree is published and
the existing release gates pass.

## Optional release fingerprint

Use [Git Bolt](https://github.com/servil-software-factory/git-bolt) on a full
clone to pin the committed source and its history. No Bolt hooks are needed.
Install once per trusted checkout and add the binary to the current shell.

```bash
cargo install git-bolt --version '=1.2.1' --locked --root "$PWD/.cache/git-bolt"
export PATH="$PWD/.cache/git-bolt/bin:$PATH"
```

After full verification, commit the staged picks together in the candidate
checkout through the normal hooks. For an already-combined base without picks,
leave HEAD at the base. From the source repository, run the following command
with the trusted candidate directory.

```bash
candidate="$HOME/CompanyOS/integration-candidates/reviewed-session"
node scripts/company-os-integrate.mjs release-pin --candidate "$candidate" > "$candidate/release-pin.json"
```

The command requires a matching `integration_verified` receipt. It checks the
committed tree and baseline, then prints a separate JSON receipt. It leaves
`verification.json` intact. Review the commit and `blake3` digest. A header
status of `absent` is normal for plain Git commits. Check `submodules` for
legacy Git links. Their recorded Git IDs are covered, but their contents
require separate verification. Verify build artifacts separately too.

For an approved release with a configured signing key, include the fingerprint
in a signed tag. The example uses `jq` and creates only a local tag. Choose
the actual release version and follow the normal publication gates.

```bash
(
  set -eu
  pin=$(jq -er .blake3 "$candidate/release-pin.json")
  commit=$(jq -er .commit "$candidate/release-pin.json")
  tag="v1.2.3+blake3-$pin"
  git -C "$candidate/checkout" tag -s "$tag" "$commit" -m "Release $tag"
)
```

Before deploying or restoring, obtain the exact tag name and digest from
the approved release record through a trusted channel. In a full clone with
Git Bolt on PATH, set `RELEASE_TAG` and `RELEASE_BLAKE3` from that record.
Verify the signature against the authorized release signer and check the
actual commit being deployed. Stop on any failure or unexpected signer.

```bash
(
  set -eu
  ref="refs/tags/${RELEASE_TAG:?}"
  git verify-tag "$ref"
  commit=$(git rev-parse --verify "$ref^{commit}")
  test "$(git rev-parse HEAD)" = "$commit"
  git bolt check "$commit" --no-shallow --expect "${RELEASE_BLAKE3:?}" --json
)
```

Use the checked commit as the build input in a clean checkout. Computing a
fresh digest from an untrusted checkout and comparing it to itself provides
no evidence of approval.

## Workflow tests

```bash
node --test scripts/company-os-integrate.test.mjs
```

The tests preserve another session's staged/unstaged files, trigger real Git
conflicts and migration-history failures, and use real temporary PostgreSQL to
prove fresh/upgrade behavior, runtime access, and cleanup after migration failure.
Database tests explicitly skip when PostgreSQL tools are unavailable. Verification
locks prevent simultaneous runs from overwriting each other's receipt; after an
interrupted process, inspect `verification.lock/owner.json` before removing a
stale lock. Each check has a ten-minute timeout.
