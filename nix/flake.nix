# Pinned toolchain for HSM-II checks and agent shells. Pilot, see
# docs/NIX_DEV_SHELL.md. Enter it with `bash scripts/dev-shell.sh`, which
# loads this directory as path:nix so the rest of the checkout is not copied
# into the Nix store.
{
  description = "HSM-II dev shell: Rust, Node, Python and the commit-check tools";

  inputs = {
    # Linux. The nixos-* channel advances only after Linux builds are cached.
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.05";
    # macOS. The *-darwin channel advances only after macOS builds are cached,
    # so `nix develop` downloads rustc instead of compiling it.
    nixpkgs-darwin.url = "github:NixOS/nixpkgs/nixpkgs-26.05-darwin";
  };

  outputs =
    { nixpkgs, nixpkgs-darwin, ... }:
    let
      systems = [
        "aarch64-darwin"
        "x86_64-darwin"
        "aarch64-linux"
        "x86_64-linux"
      ];
      pkgsFor =
        system:
        (if nixpkgs.lib.hasSuffix "-darwin" system then nixpkgs-darwin else nixpkgs).legacyPackages.${system};
    in
    {
      devShells = nixpkgs.lib.genAttrs systems (
        system:
        let
          pkgs = pkgsFor system;
        in
        {
          default = pkgs.mkShell {
            packages = with pkgs; [
              git

              # Rust from nixpkgs (1.95 on 26.05), not rustup. Cargo.toml needs >= 1.84.
              cargo
              rustc
              rustfmt
              clippy
              # Native build inputs for openssl-sys and aws-lc-sys.
              pkg-config
              openssl
              cmake

              nodejs_24
              python313
              uv

              # Commit-check tools.
              pre-commit
              gitleaks
            ];
          };
        }
      );
    };
}
