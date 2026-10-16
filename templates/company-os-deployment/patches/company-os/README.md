# Company OS source patches

Every `*.patch` file here applies to the pinned upstream tree, in file-name
order. Number them: `0001-short-description.patch`.

Make one from a Company OS checkout at the locked commit (`nix flake metadata`
shows it):

```bash
git -C ~/src/HSM-II diff > patches/company-os/0001-short-description.patch
```

A patch must not change `migrations/`, `Cargo.lock`, or either console
`package-lock.json`. The build fails if one does: those are what the release
proof and Nix's dependency fetches cover. Land such changes upstream, then
move the pin with `nix flake update company-os`.

After moving the pin, rebuild. A patch that no longer applies fails
`company-os-src` with the conflicting hunk.
