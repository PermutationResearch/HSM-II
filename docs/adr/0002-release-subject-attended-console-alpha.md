# ADR 0002: The release subject is the attended browser-Console private Alpha

- **Status:** adopted default, 2026-09-15; reversible by the founder
- **Context:** the 2026-09-15 platform-grade review (F-001, F-004) could not
  tell which product the "v1 release candidate" names. The GPUiX desktop shell
  is designated as the customer shell, but all 13 baseline capabilities in
  `docs/company-os/supported-capabilities.json` are `must-port`; the browser
  Console is the only surface with executed evidence.
- **Decision:** the release subject for the next gate is the attended,
  allowlisted, browser-Console private Alpha on dedicated infrastructure:
  Company OS API, Console, SDKs, read-first Remote MCP, and the Gestion Velora
  pack, exactly as listed in `docs/company-os/RELEASE_CANDIDATE_V1.md`. GPUiX
  desktop and hosted multi-tenant serving are preview until their own gates
  pass. No Beta, public desktop, or shared-hosting language may be used for
  this subject.
- **Consequences:** review finding F-004 is closed by narrowing, not by
  implementation; the desktop capability ledger stays `blocked` and keeps
  its `must-port` rows. The maturity gate `customer_desktop_release` therefore
  cannot pass for this subject and is out of scope for it. Reversing this
  decision reopens F-004 in full.
- **Owner:** Arnaud Bellemare (release approver, see
  `docs/company-os/OPERATIONAL_OWNERS.md`).
