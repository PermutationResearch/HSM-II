# The pinned upstream tree with this fork's patches applied.
#
# Patches may change code. They may not change what the upstream release
# proof covers (the migration set) or the dependency locks that Nix reads
# from the unpatched input at evaluation time. Change those upstream, then
# move the pin.
{
  applyPatches,
  upstream,
  patches,
  rev,
}:
(applyPatches {
  name = "company-os-src";
  src = upstream;
  inherit patches;
  postPatch = ''
    for path in \
      migrations \
      Cargo.lock \
      web/company-console/package-lock.json \
      integrations/company-os-openui/package-lock.json
    do
      if ! diff -r "${upstream}/$path" "$path" >/dev/null; then
        echo "company-os-src: a patch in patches/company-os changed $path." >&2
        echo "  Migrations and lockfiles must match the pinned upstream commit." >&2
        exit 1
      fi
    done
  '';
})
// {
  inherit upstream;
  upstreamRev = rev;
}
