# The deployment's wiring: the one composed package set, the machine
# registry, and the apps. flake.nix only routes these into outputs.
{
  self,
  nixpkgs,
  company-os,
  agenix,
}:
let
  inherit (nixpkgs) lib;

  # Order matters: later overlays see, and may override, earlier results.
  # overlays/local.nix comes last so the fork has the final word.
  overlay = lib.composeManyExtensions [
    agenix.overlays.default
    (import ../overlays/company-os.nix {
      upstream = company-os;
      patchDir = ../patches/company-os;
    })
    (import ../overlays/local.nix)
  ];

  # The single package set. Everything else reads it from here and nowhere
  # else; hosts receive it through `nixpkgs.pkgs`, which forbids per-host
  # `nixpkgs.overlays` and `nixpkgs.config`.
  pkgsFor =
    system:
    import nixpkgs {
      inherit system;
      overlays = [ overlay ];
      config = import ../overlays/config.nix;
    };

  machines = import ../machines;

  # secrets/<machine>.env.age holds the machine's Company OS credentials,
  # encrypted to its host key and the deploy users (secrets/secrets.nix).
  secretModule =
    name:
    { config, ... }:
    let
      secret = ../secrets + "/${name}.env.age";
    in
    lib.mkIf config.services.company-os.enable {
      assertions = [
        {
          assertion = builtins.pathExists secret;
          message = "secrets/${name}.env.age is missing. Set hostKey in machines/default.nix, then run: nix run .#init-secrets -- ${name}";
        }
      ];
      age.secrets.company-os.file = secret;
      services.company-os.environmentFile = config.age.secrets.company-os.path;
    };

  mkMachine =
    name:
    let
      machine = machines.${name};
    in
    nixpkgs.lib.nixosSystem {
      specialArgs = { inherit machine; };
      modules = [
        "${nixpkgs}/nixos/modules/misc/nixpkgs/read-only.nix"
        { nixpkgs.pkgs = pkgsFor machine.system; }
        { networking.hostName = lib.mkDefault name; }
        agenix.nixosModules.default
        self.nixosModules.base
        self.nixosModules.users
        self.nixosModules.company-os
        (secretModule name)
        ../machines/${name}/configuration.nix
      ];
    };

  # The first image a host boots: the machine's own configuration (users,
  # SSH, hardware) without Company OS. agenix decrypts with the host key,
  # which only exists once the host has booted; record it, run init-secrets,
  # then deploy the full configuration.
  bootstrapImage =
    name:
    let
      bootstrap = self.nixosConfigurations.${name}.extendModules {
        modules = [ { services.company-os.enable = lib.mkForce false; } ];
      };
    in
    bootstrap.config.system.build.images.${machines.${name}.imageFormat};

  apps =
    pkgs:
    let
      app = drv: description: {
        type = "app";
        program = lib.getExe drv;
        meta = { inherit description; };
      };
      machineTable = pkgs.writeText "machines.tsv" (
        lib.concatMapStrings (name: "${name}\t${machines.${name}.deployTarget}\n") (lib.attrNames machines)
      );
      verifyUpstream = pkgs.writeShellApplication {
        name = "verify-upstream";
        runtimeInputs = [
          pkgs.git
          pkgs.coreutils
          pkgs.diffutils
          pkgs.gnutar
        ];
        text = ''
          # The Nix build proves the shipped migrations equal the locked
          # commit's. This proves that commit is published on upstream main,
          # using upstream's own release verifier, which fetches over HTTPS:
          # git needs a GitHub credential for the private repository.
          manifest=$(mktemp)
          trap 'rm -f "$manifest"' EXIT
          upstream=${pkgs.company-os-src.upstream}
          sh "$upstream/infrastructure/docker/verify-migration-release.sh" \
            ${pkgs.company-os-src.upstreamRev} "$upstream/migrations" "$manifest"
          echo "verify-upstream: ${pkgs.company-os-src.upstreamRev} is on upstream main and its migrations match"
        '';
      };
    in
    {
      deploy = app (pkgs.writeShellApplication {
        name = "deploy";
        runtimeInputs = [
          pkgs.nixos-rebuild-ng
          pkgs.openssh
          pkgs.gawk
        ];
        text = ''
          # Prove the pinned Company OS commit is published, then build
          # locally, copy the closure and switch the remote host. The host
          # applies the pinned migrations to its database on switch.
          #   nix run .#deploy -- <machine> [switch|boot|test|dry-activate]
          machine=''${1:?usage: deploy <machine> [switch|boot|test|dry-activate]}
          action=''${2:-switch}
          target=$(awk -F '\t' -v m="$machine" '$1 == m { print $2 }' ${machineTable})
          if [ -z "$target" ]; then
            echo "deploy: unknown machine '$machine' (see machines/default.nix)" >&2
            exit 1
          fi
          if [ ! -f "secrets/$machine.env.age" ]; then
            echo "deploy: secrets/$machine.env.age is missing; run: nix run .#init-secrets -- $machine" >&2
            exit 1
          fi
          # Hosts are Linux. Without a local Linux builder (macOS), build on
          # the host itself; DEPLOY_BUILD_HOST picks another builder.
          build_host=''${DEPLOY_BUILD_HOST:-}
          if [ -z "$build_host" ] && [ "$(uname -s)" != Linux ]; then
            build_host=$target
          fi
          ${lib.getExe verifyUpstream}
          exec nixos-rebuild "$action" --flake ".#$machine" --target-host "$target" \
            ''${build_host:+--build-host "$build_host"} --sudo
        '';
      }) "Build a machine locally and switch it over SSH";

      init-secrets = app (pkgs.writeShellApplication {
        name = "init-secrets";
        runtimeInputs = [
          pkgs.agenix
          pkgs.openssl
          pkgs.coreutils
        ];
        text = ''
          # Generate fresh Company OS credentials for one machine and encrypt
          # them to the recipients in secrets/secrets.nix. The cleartext only
          # ever exists in this pipe.
          #   nix run .#init-secrets -- <machine>
          machine=''${1:?usage: init-secrets <machine>}
          file="$machine.env.age"
          cd secrets
          if [ -e "$file" ]; then
            echo "init-secrets: secrets/$file exists; edit it with: cd secrets && agenix -e $file" >&2
            exit 1
          fi
          hex() { openssl rand -hex 32; }
          {
            printf '# Company OS credentials for %s. Hex values only: the\n' "$machine"
            printf '# services source this file and build database URLs from it.\n'
            printf 'COMPANY_OS_MIGRATION_PASSWORD=%s\n' "$(hex)"
            printf 'COMPANY_OS_RUNTIME_PASSWORD=%s\n' "$(hex)"
            printf 'COMPANY_OS_EXECUTOR_PASSWORD=%s\n' "$(hex)"
            printf 'COMPANY_OS_RECONCILER_PASSWORD=%s\n' "$(hex)"
            printf 'COMPANY_OS_READONLY_PASSWORD=%s\n' "$(hex)"
            printf 'COMPANY_OS_VCS_BROKER_PASSWORD=%s\n' "$(hex)"
            printf 'COMPANY_OS_API_TOKEN=%s\n' "$(hex)"
            printf '# Optional model provider key. Add it with: agenix -e %s\n' "$file"
            printf '# OPENROUTER_API_KEY=\n'
          } | agenix -e "$file"
          echo "init-secrets: wrote secrets/$file; commit it."
        '';
      }) "Generate and encrypt a machine's Company OS credentials";

      verify-upstream = app verifyUpstream "Prove the pinned Company OS commit is published on upstream main";
    };
in
{
  inherit
    overlay
    pkgsFor
    machines
    mkMachine
    bootstrapImage
    apps
    ;
}
