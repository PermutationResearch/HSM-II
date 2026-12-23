# Private Company OS deployment. Fork this repository; keep the fork private.
#
# One composed package set, built once by lib.pkgsFor, feeds every output:
#
#   nixpkgs + overlays (agenix, Company OS from the pinned upstream plus
#   patches/, then overlays/local.nix)
#     -> devShells   the toolchain you deploy with
#     -> packages    company-os, company-console, bootstrap host images
#     -> checks      package builds, the NixOS VM test, every machine
#     -> nixosConfigurations   machines/, which read the same set via nixpkgs.pkgs
#     -> apps        deploy, init-secrets, verify-upstream
#
# Runbook: README.md.
{
  description = "Private Company OS deployment: machines, users, secrets, modules, patches, overlays";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.05";

    # Company OS is an input, not a vendored copy. `flake.lock` pins the exact
    # commit; `nix flake update company-os` moves it. HSM-II is private, so
    # the fetch uses your SSH key for github.com.
    company-os = {
      url = "git+ssh://git@github.com/PermutationResearch/HSM-II.git?ref=main&shallow=1";
      flake = false;
    };

    agenix = {
      url = "github:ryantm/agenix";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      company-os,
      agenix,
    }:
    let
      inherit (nixpkgs) lib;
      deployment = import ./lib {
        inherit
          self
          nixpkgs
          company-os
          agenix
          ;
      };
      inherit (deployment) pkgsFor machines;

      # Company OS and NixOS hosts are Linux-only. The dev shell and the
      # deployment apps also run on macOS, which deploys to remote Linux hosts.
      linuxSystems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      allSystems = linuxSystems ++ [
        "aarch64-darwin"
        "x86_64-darwin"
      ];
      forSystems = systems: f: lib.genAttrs systems (system: f (pkgsFor system));

      machinesOn = system: lib.filterAttrs (_: machine: machine.system == system) machines;
    in
    {
      overlays.default = deployment.overlay;

      nixosModules = {
        company-os = ./modules/company-os.nix;
        base = ./modules/base.nix;
        users = ./modules/users.nix;
      };

      nixosConfigurations = lib.mapAttrs (name: _: deployment.mkMachine name) machines;

      packages = lib.recursiveUpdate (forSystems linuxSystems (pkgs: {
        inherit (pkgs) company-os company-console company-os-src;
        default = pkgs.company-os;
      })) (
        lib.genAttrs linuxSystems (
          system:
          lib.mapAttrs' (name: _: lib.nameValuePair "image-${name}" (deployment.bootstrapImage name)) (
            machinesOn system
          )
        )
      );

      checks = forSystems linuxSystems (
        pkgs:
        {
          inherit (pkgs) company-os company-console;
          vm-company-os = import ./tests/company-os.nix { inherit pkgs self; };
        }
        // lib.mapAttrs' (
          name: _:
          lib.nameValuePair "machine-${name}" self.nixosConfigurations.${name}.config.system.build.toplevel
        ) (machinesOn pkgs.stdenv.hostPlatform.system)
      );

      devShells = forSystems allSystems (pkgs: {
        default = pkgs.mkShell {
          packages = [
            pkgs.agenix
            pkgs.age
            pkgs.nixos-rebuild-ng
            pkgs.openssh
            pkgs.nixfmt
          ];
        };
      });

      apps = forSystems allSystems (pkgs: deployment.apps pkgs);

      formatter = forSystems allSystems (pkgs: pkgs.nixfmt-tree);
    };
}
