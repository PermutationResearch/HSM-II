# Preflight — Company Passport production completion

Goal: Make Company Passport a durable, repeatable onboarding and commissioning path for any company, with Gestion Velora as the reference pack.

Risk 1: The shared tree contains active Company OS work. If this happens: add isolated Passport files first, make surgical router/onboarding edits, preserve all existing hunks, and run the shared-tree doctor before and after.

Risk 2: Uploaded evidence may be oversized, mislabeled, malicious, or unparsable. If this happens: reject unsupported types and invalid signatures before extraction, enforce per-file/body/text limits, hash every accepted file, run established parsers through their bounded execution paths, and record a redacted failure receipt.

Risk 3: Client-side safety normalization could be bypassed. If this happens: normalize and deduplicate policy rules again on the server; force outbound communications, money, legal, contracts, budgets, access changes, and physical work to approval or blocked modes.

Risk 4: A stale browser may overwrite a newer Passport. If this happens: require optimistic version matching for every durable mutation and return the current server record on conflict.

Risk 5: A commissioned company could rely on stale connectors. If this happens: fail closed for every configured required source whose freshness cannot be proven at activation time.

Abort if: implementation would weaken tenant or operator authentication, overwrite unrelated work, silently discard evidence, or activate a company without explicit change-set and authority confirmations.

Verification: focused Rust unit/route tests, migration contract checks, Passport model/surface tests, TypeScript, production build, shared-tree doctor, diff checks, and browser QA where the local stack is available.
