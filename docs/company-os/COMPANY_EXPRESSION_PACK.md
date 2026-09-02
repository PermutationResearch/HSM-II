# Company Expression Pack

An Expression Pack is a read-only, digest-pinned projection of an exact
promoted `company_skills` row. Its portable `SKILL.md` body carries judgment;
foundation and asset entries are bounded references and are never loaded as
model instructions.

The portable body is Agent Skills-compatible front matter: `name` and
`description` are required alongside the `expression` contract. Every
foundation or asset reference carries a non-empty version, media type, SHA-256
digest, and an explicit `internal_approved` or `public_approved` rights state.
The projection refuses unknown surfaces, missing stored eval fixtures,
non-promoted or quarantined skills, and invalid publication claims.

Tasks opt in explicitly with a capability reference:

```json
{"kind":"pack","ref":"expression:company-artifact-design","role":"required"}
```

Duplicate required references converge; distinct required expression packs are
ambiguous and refuse. Reads require the Company API bearer and a company read
principal. `publication: private` is the default, and even `public_eligible`
requires a trusted skill, an approval reference, and exclusively
`public_approved` resources. It still does not create a public route: public
delivery is not implemented.

The canonical projection digest binds the company, skill ID/slug/version,
immutable Company Skill content hash, exact body hash, complete expression
specification, and selected surface. The Markdown endpoint returns that digest
in `x-expression-pack-digest`; its ETag separately identifies the exact body.
Front-matter evidence summaries are descriptive only. Stored eval fixtures and
promotion evidence remain authoritative.
