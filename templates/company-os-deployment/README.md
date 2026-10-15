# Company OS deployment template

Fork this directory into its own **private** repository. That repository is
your Company OS deployment. Company OS stays upstream as a pinned flake input.
Your fork owns everything specific to you:

| Path | What you own there |
| --- | --- |
| `machines/` | the hosts: registry (`default.nix`), one `configuration.nix` and `hardware.nix` each |
| `users/` | who can log in and who can deploy |
| `secrets/` | per-machine credentials, encrypted with [agenix](https://github.com/ryantm/agenix) |
| `modules/` | NixOS modules: Company OS, the shared base, users |
| `patches/company-os/` | source patches applied to the pinned upstream |
| `overlays/` | package overrides (`local.nix`) and nixpkgs `config` |

## One package set, used everywhere

This follows the overlay model from [ghuntley.com/nix](https://ghuntley.com/nix/):
fix a package once in an overlay, and every place that builds from the set gets
the fix.

`lib/default.nix` composes nixpkgs with three overlays, in this order:

1. agenix
2. Company OS, built from the locked upstream commit plus `patches/company-os/*.patch`
3. `overlays/local.nix`

`pkgsFor` turns that into a single package set, and every output reads it:

- `devShells`: `nix develop` gives you agenix, age, nixos-rebuild and nixfmt.
- `packages`: `company-os`, `company-console`, and `image-<machine>`.
- `checks`: both package builds, the NixOS VM test `vm-company-os`, and `machine-<name>` for every machine.
- `nixosConfigurations`: every machine. Hosts receive the set through `nixpkgs.pkgs` in read-only mode, so no host can drift onto its own overlays or `nixpkgs.config`.
- `apps`: `deploy`, `init-secrets`, `verify-upstream`.

So a patch in `patches/company-os/` reaches all of them at once: the VM test,
the host image, and the deployed host.

## First run

You need Nix with flakes enabled, an SSH key that GitHub accepts for
`PermutationResearch/HSM-II`, and a Linux host to deploy to.

1. **Pin upstream.** The lock file ships with nixpkgs and agenix pinned. This
   step adds Company OS at the current tip of upstream `main`:

   ```bash
   nix flake lock
   ```

2. **Add yourself.** In `users/default.nix`, replace `REPLACE_ME` with your
   public key. Evaluation refuses a machine while a placeholder remains.

3. **Describe the machine.** Edit the `example` entry in `machines/default.nix`
   (or copy `machines/example/` to a new name and register it). Replace
   `machines/<name>/hardware.nix` with the host's
   `nixos-generate-config --show-hardware-config`.

4. **Boot the host.** Install NixOS the usual way, or build the bootstrap image
   and boot it:

   ```bash
   nix build .#image-example
   ```

   The bootstrap image is the machine's own configuration without Company OS.
   It has your users and SSH, but no secrets yet, because agenix decrypts with
   a host key that only exists once the host has booted.

5. **Encrypt the credentials.** Record the host key in `hostKey`:

   ```bash
   ssh-keyscan -t ed25519 company-os.example.com
   ```

   Then generate the machine's credentials and encrypt them to the host key
   and every deploy user:

   ```bash
   nix run .#init-secrets -- example
   ```

   Commit `secrets/example.env.age`. The cleartext never touches disk. It
   holds the five database lane passwords, the VCS broker password and the API
   token. To add a provider key such as `OPENROUTER_API_KEY`, run
   `cd secrets && agenix -e example.env.age`.

6. **Deploy.**

   ```bash
   nix run .#deploy -- example
   ```

   `deploy` first runs `verify-upstream`. It proves the locked commit is
   published on upstream `main` and that its migrations match. Then it builds
   the system and switches the host. On macOS, which has no Linux builder, the
   build runs on the host itself; set `DEPLOY_BUILD_HOST` to build elsewhere.
   A failed migration fails the switch.

Once deployed, the API and console listen on `127.0.0.1`. Reach the console
through an SSH tunnel:

```bash
ssh -L 3050:127.0.0.1:3050 admin@company-os.example.com
```

For remote access, follow the commented nginx and ACME block in
`machines/example/configuration.nix`.

## Day two

- **Move to newer Company OS.** Run `nix flake update company-os`, then the VM
  test, then `deploy`.
- **Patch Company OS.** Add `patches/company-os/NNNN-name.patch` (rules in
  [its README](patches/company-os/README.md)). A patch that touches
  `migrations/` or a lockfile fails the build. Land those changes upstream
  instead.
- **Override a package.** Edit `overlays/local.nix`.
- **Add a person.** Edit `users/default.nix`, then run
  `cd secrets && agenix --rekey`, then deploy.
- **Add a machine.** Register it in `machines/default.nix`, copy
  `machines/example/`, boot, run `init-secrets`, deploy.

## Checks

```bash
nix flake check
```

```bash
nix build .#checks.x86_64-linux.vm-company-os -L
```

The VM test boots the Company OS module on test credentials, with no agenix.
It checks:

- the six database logins and the `vector` and `pgcrypto` extensions;
- migrations;
- API health;
- that the API answers the bearer token and refuses requests without it;
- the console, and the console's proxy to the API.

It needs a Linux builder with KVM.

A fresh fork's `nix flake check` stops at `machine-example` until steps 2 and
5 are done. That is deliberate: those assertions are the to-do list for a
deployable machine.

## How the release proof survives Nix

A release `hsm_console` applies only migrations it can prove are published
upstream. Upstream's Docker build proves this by fetching `origin/main` and
then embedding a manifest. The Nix sandbox cannot reach the private
repository, so this template splits the proof:

- **Build time.** `company-os-migration-manifest` records the locked commit
  and the SHA-384 of each migration in that commit. `company-os-src` fails if
  a patch changes `migrations/`, `Cargo.lock` or a `package-lock.json`. The
  binary therefore embeds exactly the pinned commit's migration set.
- **Deploy time.** `nix run .#deploy` runs upstream's own
  `verify-migration-release.sh` against the locked commit. It refuses to
  switch a host unless that commit is on upstream `main`. You can also run it
  alone with `nix run .#verify-upstream`. It fetches over HTTPS, so git needs
  a GitHub credential for the repository.

Do not deploy with `--override-input company-os` pointing at an unpublished
checkout. The build would label that checkout's migrations as the pinned
release.

## Differences from upstream's Docker Compose

- Postgres is the NixOS service, `postgresql_16` with pgvector, not a
  container. The bootstrap unit runs upstream's role script as the `postgres`
  superuser. It also creates the `vector` and `pgcrypto` extensions, which
  the non-superuser migration owner cannot create.
- Migrations run in `company-os-migrate.service` before the API starts, like
  upstream's Fly `release_command`. Compose instead migrates on the API's
  first boot.
- Credentials reach services through systemd `LoadCredential`. The console
  receives only the API token.
- `HSM_DOCKER_BASH=1` is kept: model-authored shell fails closed unless you
  give the `company-os` user a Docker boundary.
- Observability (`HSM_OTEL_*`) and the credential gateway are not wired. Set
  them through `services.company-os.settings` once you run those services.
