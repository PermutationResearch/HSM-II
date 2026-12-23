# Company OS from the pinned upstream input, with this fork's patches.
#
# Every Company OS package builds from `company-os-src`: the locked upstream
# commit with patches/company-os/*.patch applied in file-name order. Patch
# once here and the dev shell, checks, VM test, images and hosts all get it.
{ upstream, patchDir }:
final: prev:
let
  inherit (prev) lib;

  patches = map (name: patchDir + "/${name}") (
    lib.sort lib.lessThan (
      lib.attrNames (
        lib.filterAttrs (name: type: type == "regular" && lib.hasSuffix ".patch" name) (
          builtins.readDir patchDir
        )
      )
    )
  );

  rev =
    upstream.rev
      or (throw "company-os must be locked to a committed Git revision (run `nix flake lock`); a dirty or path input has no release identity");
in
{
  company-os-src = final.callPackage ../pkgs/company-os/source.nix {
    inherit upstream patches rev;
  };

  company-os-migration-manifest = final.callPackage ../pkgs/company-os/migration-manifest.nix {
    inherit upstream rev;
  };

  company-os = final.callPackage ../pkgs/company-os { };

  company-console = final.callPackage ../pkgs/company-console { };
}
