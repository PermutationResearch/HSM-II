# Outside-agent host regression

Run from the repository root:

```sh
bash scripts/test-company-os-outside-agents.sh
```

Requires PostgreSQL 16+ (`OUTSIDE_AGENTS_PG_BIN` can name its bin directory) and
cached Rust dependencies; Cargo runs offline. The runner creates a disposable
PostgreSQL cluster, applies the actual outside-agent migration against a minimal
identity schema, and removes its cluster on exit. It never connects to Company
OS's configured database. A sandbox must permit PostgreSQL shared memory and
Unix sockets.

The harness includes the production route source by path. ConsoleState and the
pre-existing principal credential verifier are explicit fixture seams: fixture
human and bridge credentials resolve only their seeded principal records. This
does not verify the full Company OS transport middleware, principal issuer, or
production migration chain. Credential hashing uses SHA-256; fixture credential
minting uses random UUIDs. The production mint and verifier remain unchanged.

Coverage includes registered callback binding and authoritative client names,
human-only consent and refusal receipts, S256 PKCE, one-use authorization codes,
refresh rotation, access introspection, read/manage tool ceilings, action
settlement, human revocation, device lapse/reactivation, tenant RLS, and the
runtime role's restricted human authority locking boundary. Governance receipts
are checked for raw OAuth credentials.
