# ADR 0001: GPUiX is the canonical self-serve desktop

- Status: **superseded on 2026-09-16 by [ADR 0004](../../adr/0004-zeron-desktop-is-canonical.md)** — the Zeron-based `company-os-desktop` is the Company OS Desktop and the GPUiX port is abandoned. Kept for history; nothing below is current direction.
- Date: 2026-08-28
- Decision owners: Company OS product and engineering

## Context

Company OS needs one installable customer product for nontechnical operators.
The browser Console and the existing raw-Rust GPUI desktop prove substantial
behavior, but neither currently provides the required self-contained first-run,
recovery, upgrade, and uninstall lifecycle. Shipping Electron as another shell
would add a second renderer and update channel without closing those gaps.

GPUiX renders React and TypeScript directly through GPUI. It does not embed
Electron, a browser DOM, a WebView, or a customer-installed JavaScript runtime.
The existing Rust desktop engine, Company OS projections, RPC contracts, and
updater remain useful behind a process boundary.

## Decision

The sole customer desktop is **Company OS**:

- application bundle: `Company OS.app`;
- customer executable: `company-os-desktop` (compiled GPUiX/Bun application);
- runtime executable: `company-os-runtime` (packaged Rust supervisor and
  headless engine; this rename is part of the release cutover);
- bundle identifier: `com.hsmii.companyos.desktop`;
- release targets: macOS 12.0 or later on Apple silicon and Intel, with each
  architecture independently gated; the current feasibility evidence covers
  Apple silicon only;
- one version, update feed, support matrix, and release-readiness report.

GPUiX owns the only customer window and renderer process. Raw GPUI remains the
native GPU substrate used by GPUiX, not a second product shell. Because GPUiX
and the existing Rust UI pin different GPUI forks, they must not be linked into
one renderer process.

The authority boundaries do not move into the UI:

- PostgreSQL Company OS remains the business ledger;
- `hsm_console` remains the local Company OS API authority;
- the Rust runtime owns supervision and bounded projections;
- GPUiX receives typed, authenticated local projections and sends typed
  actions;
- provider, database, operator, and company-principal secrets never enter
  GPUiX state or logs.

Distribution uses `bun build --compile`. The application bundle must also
contain the Rust runtime, `hsm_console`, PostgreSQL 16, pgvector, migrations,
required dynamic libraries, update/uninstall helpers, licenses, an SBOM, and a
machine-readable release manifest. A customer must not install or locate Bun,
Node, Rust, Cargo, Homebrew, Docker, a repository, or environment files.

## Capability policy

[`supported-capabilities.json`](../supported-capabilities.json) is the
fail-closed release inventory. A feature is customer-supported only when it is
listed as `release-supported` and its evidence gates pass for the same release
candidate. `must-port` blocks release. `preview` is excluded from the complete
functionality claim and customer navigation. `developer-only` must be absent
from production builds.

The web Company Console is temporarily an internal administration and API
reference surface. The old raw-GPUI UI is a behavior/backend donor during the
migration. The Electron Console shell is non-canonical and must not be shipped
as a fallback. Capability work consolidates into GPUiX or is deliberately
removed from the release claim; it does not create another customer shell.

## Release consequences

The release stays blocked until one candidate passes all of these gates:

1. signed, notarized, stapled, dependency-closed DMG plus update and uninstall;
2. one resumable company/identity/model/proof-task first-run wizard;
3. a typed plain-language recovery action for every product-visible block;
4. a clean production profile and empty database;
5. repeated clean-machine install, reboot, upgrade, workflow, provider-failure
recovery, retry, and uninstall evidence.

The current loopback WebSocket RPC is unauthenticated. It is acceptable for the
bounded feasibility slice only and is a production release blocker. The final
transport must be device-bound, authenticated, replay-resistant, permissioned,
and covered by negative-path tests.
