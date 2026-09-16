# ADR 0004: The Zeron-based `company-os-desktop` is the Company OS Desktop; the GPUiX port is abandoned

- **Status:** adopted by the founder, 2026-09-16; supersedes
  [`docs/company-os/adr/0001-canonical-self-serve-desktop.md`](../company-os/adr/0001-canonical-self-serve-desktop.md)
  and the GPUiX references in [ADR 0002](0002-release-subject-attended-console-alpha.md).
- **Context:** ADR 0001 (2026-08-28) named a Bun/React-through-GPUI shell
  (`external/company-os-desktop/apps/gpuix/`) the canonical customer desktop
  and reclassified the existing native GPUI application as a "raw-GPUI donor".
  Every one of the 13 baseline capabilities in
  `docs/company-os/supported-capabilities.json` was then marked `must-port`,
  a status whose definition was literally "blocks release until implemented
  and evidenced in GPUiX". Those capabilities already exist in the Company
  Console or in the native desktop; the only thing the ledger was blocking on
  was a port to a shell that had no commit history of its own and that the
  packaging script never built. `scripts/package-macos.sh` builds
  `cargo build --release -p company-os-desktop` (`apps/zeron`), and
  `scripts/install-company-os-desktop-app.sh` installs that binary as
  `Company OS.app`. The product and its release tooling already disagreed with
  ADR 0001.
- **Decision:** the Company OS Desktop is the native GPUI application built
  from `external/company-os-desktop/apps/zeron` as the `company-os-desktop`
  binary (the Comet/Zeron fork, MIT). It is the only customer shell. The GPUiX
  port is abandoned: `apps/gpuix/` is not a product surface, is excluded from
  every release claim, capability ledger, and maturity gate, and may be removed
  from the fork at any time without a further decision.
- **Consequences:**
  - `docs/company-os/supported-capabilities.json` declares
    `canonicalShell: "zeron"`; its per-capability `shellSurface` names a Zeron
    view (`crates/ui/src/...`) or is `null` when no native surface exists
    yet. The status `must-port` is retired and replaced by `must-prove`:
    "present in the canonical shell or the Console, but not yet evidenced for
    the release candidate; blocks release". Nothing is promoted to
    `release-supported` by this decision — that still requires evidence
    gates to pass.
  - `config/company-os-approval-projection-inventory.v1.json` maps native
    destinations to Zeron code only. Rows without a Zeron surface stay
    `missing`; the inventory test still rejects paper-complete rows.
  - `config/company-os-maturity-gates.v1.json` keeps the same four desktop
    requirements (signed and notarized package, guided first run, recovery /
    upgrade / uninstall, supported-matrix repeatability); they now measure the
    Zeron package. Its source paths point at this ADR.
  - The browser Console remains the attended private-Alpha subject of ADR
    0002; that decision is unchanged. Only its description of GPUiX as the
    designated desktop is superseded.
  - Release consequences that were true of GPUiX and remain true of Zeron:
    no Developer ID signing or notarization is configured
    (`package-macos.sh` ad-hoc signs unless `CODESIGN_IDENTITY` is set), the
    download manifest is `published: false`, and no clean-machine lifecycle
    evidence exists. Those, not a shell port, are what block the desktop
    release.
- **Reversal:** a future ADR may re-open a renderer migration, but it must
  first show that the native shell cannot meet a named customer requirement;
  "newer renderer" is not a reason.
