-- Bind newly issued authority to immutable registry rows and retain a
-- first-class lifecycle audit trail. Text names remain as display snapshots.
ALTER TABLE company_principal_tokens
    ADD COLUMN IF NOT EXISTS principal_kind TEXT,
    ADD COLUMN IF NOT EXISTS principal_id UUID,
    ADD COLUMN IF NOT EXISTS revoked_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS revoked_by TEXT,
    ADD COLUMN IF NOT EXISTS revocation_reason TEXT,
    ADD COLUMN IF NOT EXISTS rotated_from UUID REFERENCES company_principal_tokens(id) ON DELETE SET NULL;

ALTER TABLE company_delegations
    ADD COLUMN IF NOT EXISTS grantor_kind TEXT,
    ADD COLUMN IF NOT EXISTS grantor_id UUID,
    ADD COLUMN IF NOT EXISTS grantee_kind TEXT,
    ADD COLUMN IF NOT EXISTS grantee_id UUID,
    ADD COLUMN IF NOT EXISTS revoked_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS revoked_by TEXT,
    ADD COLUMN IF NOT EXISTS revocation_reason TEXT;

UPDATE company_principal_tokens t
   SET principal_kind = 'company_agent', principal_id = a.id
  FROM company_agents a
 WHERE t.principal_id IS NULL AND a.company_id=t.company_id AND a.name=t.principal;
UPDATE company_principal_tokens t
   SET principal_kind = 'agent_binding', principal_id = b.id
  FROM agent_bindings b
 WHERE t.principal_id IS NULL AND b.company_id=t.company_id AND b.label=t.principal
   AND 1 = (SELECT count(*) FROM agent_bindings b2 WHERE b2.company_id=t.company_id AND b2.label=t.principal);
UPDATE company_principal_tokens SET status='revoked', revoked_at=now(),
       revocation_reason='legacy credential could not be bound to one immutable active principal'
 WHERE status='active' AND (
   principal_id IS NULL OR
   (SELECT count(*) FROM company_agents a WHERE a.company_id=company_principal_tokens.company_id AND a.name=company_principal_tokens.principal AND a.status='active')
   + (SELECT count(*) FROM agent_bindings b WHERE b.company_id=company_principal_tokens.company_id AND b.label=company_principal_tokens.principal AND b.status='active') <> 1
 );

UPDATE company_delegations d
   SET grantor_kind='company_agent', grantor_id=a.id
  FROM company_agents a
 WHERE d.grantor_id IS NULL AND a.company_id=d.company_id AND a.name=d.grantor;
UPDATE company_delegations d
   SET grantee_kind='company_agent', grantee_id=a.id
  FROM company_agents a
 WHERE d.grantee_id IS NULL AND a.company_id=d.company_id AND a.name=d.grantee;
UPDATE company_delegations d
   SET grantor_kind='agent_binding', grantor_id=b.id
  FROM agent_bindings b
 WHERE d.grantor_id IS NULL AND b.company_id=d.company_id AND b.label=d.grantor
   AND 1=(SELECT count(*) FROM agent_bindings b2 WHERE b2.company_id=d.company_id AND b2.label=d.grantor);
UPDATE company_delegations d
   SET grantee_kind='agent_binding', grantee_id=b.id
  FROM agent_bindings b
 WHERE d.grantee_id IS NULL AND b.company_id=d.company_id AND b.label=d.grantee
   AND 1=(SELECT count(*) FROM agent_bindings b2 WHERE b2.company_id=d.company_id AND b2.label=d.grantee);

UPDATE company_delegations SET status='revoked', revoked_at=now(),
       revocation_reason='legacy delegation could not be bound to immutable grantor and grantee identities'
 WHERE status='active' AND (grantor_id IS NULL OR grantee_id IS NULL
   OR (SELECT count(*) FROM company_agents a WHERE a.company_id=company_delegations.company_id AND a.name=company_delegations.grantor AND a.status='active')
      + (SELECT count(*) FROM agent_bindings b WHERE b.company_id=company_delegations.company_id AND b.label=company_delegations.grantor AND b.status='active') <> 1
   OR (SELECT count(*) FROM company_agents a WHERE a.company_id=company_delegations.company_id AND a.name=company_delegations.grantee AND a.status='active')
      + (SELECT count(*) FROM agent_bindings b WHERE b.company_id=company_delegations.company_id AND b.label=company_delegations.grantee AND b.status='active') <> 1);

UPDATE company_delegations SET status='revoked', revoked_at=now(),
       revocation_reason='legacy delegation had no mandatory expiration'
 WHERE status='active' AND expires_at IS NULL;

UPDATE company_delegations SET status='expired'
 WHERE status='active' AND expires_at IS NOT NULL AND expires_at <= now();

WITH ranked AS (
  SELECT id, row_number() OVER (
    PARTITION BY company_id, grantee_kind, grantee_id, action_scope
    ORDER BY created_at DESC, id DESC
  ) AS rn
  FROM company_delegations WHERE status='active'
)
UPDATE company_delegations d SET status='revoked', revoked_at=now(),
       revocation_reason='superseded duplicate legacy delegation'
  FROM ranked r WHERE d.id=r.id AND r.rn>1;

CREATE UNIQUE INDEX IF NOT EXISTS uq_company_active_delegation_scope
    ON company_delegations(company_id, grantee_kind, grantee_id, action_scope)
    WHERE status='active';
CREATE INDEX IF NOT EXISTS idx_principal_token_identity
    ON company_principal_tokens(company_id, principal_kind, principal_id, status);
CREATE INDEX IF NOT EXISTS idx_delegation_grantee_identity
    ON company_delegations(company_id, grantee_kind, grantee_id, action_scope, status);

ALTER TABLE company_principal_tokens
    ADD CONSTRAINT company_principal_tokens_active_identity_chk
    CHECK (status <> 'active' OR (principal_kind IN ('company_agent','agent_binding') AND principal_id IS NOT NULL));
ALTER TABLE company_delegations
    ADD CONSTRAINT company_delegations_active_identity_chk
    CHECK (status <> 'active' OR (grantor_kind IN ('company_agent','agent_binding') AND grantor_id IS NOT NULL
                              AND grantee_kind IN ('company_agent','agent_binding') AND grantee_id IS NOT NULL
                              AND expires_at IS NOT NULL));

-- Missing provenance is untrusted. Internal receipt writers must opt in to
-- system origin explicitly; caller/legacy inserts fail closed as external.
UPDATE governance_events SET origin='external';
ALTER TABLE governance_events ALTER COLUMN origin SET DEFAULT 'external';
