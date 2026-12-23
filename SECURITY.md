# Security Policy

## Supported versions

Company OS (HSM-II) is in an invite-only private preview. There are no
release-supported versions yet: the release gate in
[`docs/company-os/supported-capabilities.json`](docs/company-os/supported-capabilities.json)
is `blocked`. Security fixes land on `main` only. We do not backport to tagged
builds, packaged desktop builds, or older preview checkouts.

## Reporting a vulnerability

Please report privately. Do not open a public issue or pull request for a
suspected vulnerability.

Use GitHub private vulnerability reporting for this repository
(`PermutationResearch/HSM-II`): open the **Security** tab, choose **Report a
vulnerability**, and submit a draft security advisory. If that option is not
available to you, open a public issue that says only that you need a private
channel for a security report, with no technical details, and a maintainer will
arrange one.

Include, as far as you can:

- the affected component and commit (for example `src/company_os/...`, the
  Company Console route, or a launcher script) and how you ran it;
- the impact, and the privilege or access an attacker needs;
- steps or a minimal proof of concept that reproduces it;
- any logs or output, with secrets and personal data removed.

## What to expect

This is a small team. We aim to acknowledge a report within a few working days
and to tell you whether we consider it in scope. We have no fixed fix timeline
and do not offer a bug bounty. We will credit you in the advisory if you want
that. Please give us a reasonable chance to fix an issue before disclosing it.

## Scope

In scope: the Rust server and binaries (`src/`, `crates/`), the Company Console
(`web/company-console/`), the launcher and install scripts (`scripts/`,
`install.sh`), and the authentication, tenancy, approval, and ledger boundaries
they enforce.

Out of scope:

- the legacy `personal_agent` runtime and other research code kept for
  reference;
- findings that need an operator who already holds the Company OS operator
  secret or a database superuser;
- the opt-in development open mode (`HSM_OPERATOR_AUTH_OPEN=1`), which is
  documented as unauthenticated and local-only;
- third-party services and models that Company OS connects to;
- denial of service from unbounded local resource use on a single-user machine.
