# Nix Dev Shell (pilot)

Status, 2026-10-07: **pilot, verified on one Mac (aarch64-darwin, Nix
2.35.2).** The first `dev-shell.sh` run fetched everything from
cache.nixos.org (only Node's wrapper built locally) and put 4.7 GB in the
store. `cargo check --lib` passed in the shell, cold, in 5 min 23 s with 2
jobs. Both shell tests pass under macOS bash 3.2 and under the shell's bash
5.3, and `--agent` refuses `push --force` against the shell's real git. Not
yet tried: Linux, Intel Macs, the console tests, and agent workers running in
the shell. Nothing in the commit or push hooks needs Nix; the shell is opt-in.

The idea comes from Geoffrey Huntley's
[post on Nix overlays](https://ghuntley.com/nix/): one pinned definition for the
toolchain every session uses, plus a git that agents cannot use to rewrite
history.

## What it gives you

- **One toolchain for every session and worktree.** Rust 1.95, Node 24,
  Python 3.13, uv, pre-commit and gitleaks, from nixpkgs 26.05
  (`nixpkgs-26.05-darwin` on macOS, `nixos-26.05` on Linux), pinned by
  `nix/flake.lock`. A check that passes in the shell means the same thing in
  every checkout.
- **A guarded git for agents.** `bash scripts/dev-shell.sh --agent ...` puts
  `scripts/agent-bin/git` first on PATH.

Not included: Postgres, Chromium for Playwright, or production images. Add
them only when the pilot shows the shell is worth keeping.

## Install Nix and run it the first time

These steps are yours: the installer creates a volume and system users and
asks for your password. Official instructions:
[nix.dev/install-nix](https://nix.dev/install-nix).

```bash
curl -L https://nixos.org/nix/install | sh
```

Open a new terminal, then build the shell. (In a shell that started before
the install, `dev-shell.sh` still finds Nix in
`/nix/var/nix/profiles/default`.) The first run downloads the
toolchain (4.7 GB on aarch64-darwin) and writes `nix/flake.lock`:

```bash
bash scripts/dev-shell.sh rustc --version
```

Commit `nix/flake.lock`; it is what pins the versions. To move to newer
packages later:

```bash
nix --extra-experimental-features 'nix-command flakes' flake update --flake path:nix
```

Disk: on macOS the store is an APFS volume in the same container as `/`, so it
uses the same free space the Rust builds need (keep 4 GiB free before a Rust
build). Check `df -h /` after the first run. Reclaim
space from old generations with:

```bash
nix-collect-garbage -d
```

## Run the checks in the shell

Prefix any check with `bash scripts/dev-shell.sh`:

```bash
bash scripts/dev-shell.sh bash scripts/cargo-reliable.sh check --lib
```

```bash
bash scripts/dev-shell.sh npm --prefix web/company-console test
```

The verified Rust run kept build output off the internal disk and skipped the
global sccache wrapper, whose cache would otherwise refill `~/Library/Caches`:

```bash
bash scripts/dev-shell.sh env HSM_CARGO_TARGET_DIR=/Volumes/HSMAuditBuildCache/nix-dev-shell-target CARGO_BUILD_JOBS=2 RUSTC_WRAPPER= CARGO_BUILD_RUSTC_WRAPPER= bash scripts/cargo-reliable.sh check --lib
```

Once `scripts/check-before-commit.sh` and `scripts/check-before-push.sh` land
from `chore/pre-commit-local-checks`, run the push gate the same way:

```bash
bash scripts/dev-shell.sh bash scripts/check-before-push.sh --rust
```

`scripts/dev-shell.sh` loads the flake as `path:<root>/nix`, so Nix copies
only `nix/` into the store. `nix develop` from the repository root would copy
every tracked file (about 200 MB) again after each change.

Expect one difference at first: rustup here has Rust 1.93 and the shell has
1.95, so `rustfmt` may format a few constructs differently. If the rustfmt hook
disagrees between the two, the pinned shell is the one to trust.

## The agent shell and the guarded git

```bash
bash scripts/dev-shell.sh --agent bash
```

Use `--agent` only for coding-agent sessions that edit this repository, such
as Claude Code or Codex. **Never run the Company OS server or its workers under
`--agent`.** They call `git` from PATH for operations the guard refuses on
purpose, and they already go through their own governed path
(`src/company_os/vcs_backend.rs`, with sandbox and policy checks). Under the
guard, these fail:

| Code | What it does | Refused because |
| --- | --- | --- |
| `src/company_os/vcs_backend.rs` | creates isolated workspaces with `-c core.hooksPath=/dev/null`, so untrusted repository hooks never run | `core.hooksPath` |
| `src/company_os/canonical_promotion.rs` | commits promoted canonical entries | `--no-verify` |
| `src/tools/git_tools.rs` | the agent commit tool, when called with `no_verify: true` | `--no-verify` |
| `scripts/company-os-dist-sync.sh` | release script that moves a version tag | `push -f` |

The plain shell (`dev-shell.sh` without `--agent`) is safe for anything. It
puts its tools ahead of yours on PATH and keeps the rest, so `jj`, Docker
and Homebrew tools still resolve.

`scripts/agent-bin/git` refuses, and exits 1, for:

- force pushes: `push -f`, `--force`, `--force-with-lease`, `+refspec`, and any
  abbreviation git accepts, such as `--forc`;
- remote deletions: `push --delete`, `-d`, `:branch`, `--mirror`, `--prune`;
- hook skips: `--no-verify` on any command, and `commit -n`;
- config that turns hooks off or changes what a plain push sends:
  `core.hooksPath`, `alias.*`, `remote.*.push` and `remote.*.mirror`, whether
  written with `git config`, passed with `-c` or `--config-env`, or set
  through `GIT_CONFIG_PARAMETERS` or `GIT_CONFIG_KEY_n`;
- aliases that expand to any of the above, and shell aliases (`!...`).

Everything else runs the next `git` on PATH unchanged. The guard also works
without Nix: put `scripts/agent-bin` first on PATH.

Known costs:

- Each guarded call takes about 25 ms longer (measured: `git status` 106 ms
  vs 81 ms), because the guard starts bash and looks up aliases.
- Any argument spelled `--no-verify` is refused, even as a search pattern:
  `git grep --no-verify` fails. Put patterns after `--`, as in
  `git grep -- --no-verify`.

It is a speed bump, not a security boundary. An agent can still call
`/usr/bin/git` by path, edit `.git/config` directly, or point
`GIT_CONFIG_GLOBAL` at its own file. Branch protection on the remote is the
real control.

Tests:

```bash
bash scripts/agent-git-guard.test.sh
```

```bash
bash scripts/dev-shell.test.sh
```

## Next steps if the pilot holds

1. Run the console tests in the shell.
2. Start unattended coding-agent sessions (Claude Code, Codex) inside
   `dev-shell.sh --agent`. Keep the Company OS runtime outside it, for the
   reasons above.
3. To close the `/usr/bin/git` bypass, replace the wrapper with a git built
   with a patch, and leave the agent shell no other git. **Do not patch it
   with an overlay** (`git = prev.git.overrideAttrs …`). An overlay replaces
   `git` for the whole package set, so every package that uses git while it
   builds, LLVM and rustc among them, gets a new hash. cache.nixos.org has
   no builds for those, so Nix compiles them all locally: hours of work and
   far more disk than this Mac has free. Define the patched git as its own
   package and use it only in the agent shell:

   ```nix
   agentGit = pkgs.git.overrideAttrs (old: {
     patches = (old.patches or [ ]) ++ [ ./git-no-force-push.patch ];
   });
   ```

   Before committing, run `nix build --dry-run` on the shell. Its "will be
   built" list should name only the patched git. `git-minimal` is a smaller
   base if build time matters.
4. Only then consider building `infrastructure/docker/Dockerfile` from the
   same flake (`dockerTools.buildLayeredImage`).

## Deploying Company OS with Nix

`templates/company-os-deployment/` applies the same overlay idea to
deployment. It is a flake you fork into a private repository: Company OS is a
pinned input, and one composed package set feeds the dev shell, checks, a
NixOS VM test, host images and `nix run .#deploy`. Its README is the runbook.
