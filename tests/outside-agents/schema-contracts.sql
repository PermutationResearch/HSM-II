\set ON_ERROR_STOP on
CREATE ROLE hsm_company_runtime NOLOGIN;
CREATE ROLE hsm_company_migration_owner NOLOGIN NOBYPASSRLS;
GRANT CREATE ON SCHEMA public TO hsm_company_migration_owner;
CREATE FUNCTION app_current_company_id() RETURNS uuid LANGUAGE sql STABLE AS $$SELECT nullif(current_setting('app.current_company_id',true),'')::uuid$$;
CREATE FUNCTION company_set_tenant_context(uuid) RETURNS text LANGUAGE sql AS $$SELECT set_config('app.current_company_id',$1::text,true)$$;
CREATE TABLE companies(id uuid PRIMARY KEY DEFAULT gen_random_uuid());
CREATE TABLE human_identities(id uuid PRIMARY KEY DEFAULT gen_random_uuid(),status text DEFAULT 'active');
CREATE TABLE human_devices(id uuid PRIMARY KEY DEFAULT gen_random_uuid(),human_identity_id uuid REFERENCES human_identities(id),status text DEFAULT 'active');
CREATE TABLE company_human_memberships(id uuid PRIMARY KEY DEFAULT gen_random_uuid(),company_id uuid REFERENCES companies(id),human_identity_id uuid REFERENCES human_identities(id),status text DEFAULT 'active',role text DEFAULT 'owner',authorization_version bigint DEFAULT 1,UNIQUE(company_id,id));
CREATE TABLE company_device_authorizations(id uuid PRIMARY KEY DEFAULT gen_random_uuid(),company_id uuid REFERENCES companies(id),membership_id uuid REFERENCES company_human_memberships(id),device_id uuid REFERENCES human_devices(id),status text DEFAULT 'active',authorization_version bigint DEFAULT 1,expires_at timestamptz);
CREATE TABLE company_principal_tokens(id uuid PRIMARY KEY DEFAULT gen_random_uuid(),company_id uuid,principal_id uuid,principal_kind text,status text DEFAULT 'active',expires_at timestamptz DEFAULT clock_timestamp()+interval '1 hour',device_authorization_id uuid,authorization_version bigint DEFAULT 1);
GRANT SELECT ON ALL TABLES IN SCHEMA public TO hsm_company_runtime;
ALTER TABLE companies OWNER TO hsm_company_migration_owner;
ALTER TABLE human_identities OWNER TO hsm_company_migration_owner;
ALTER TABLE human_devices OWNER TO hsm_company_migration_owner;
ALTER TABLE company_human_memberships OWNER TO hsm_company_migration_owner;
ALTER TABLE company_device_authorizations OWNER TO hsm_company_migration_owner;
ALTER TABLE company_principal_tokens OWNER TO hsm_company_migration_owner;
SET ROLE hsm_company_migration_owner;
\i migrations/20261012020000__outside_agent_consent.sql
RESET ROLE;
BEGIN;
INSERT INTO companies VALUES('10000000-0000-0000-0000-000000000001'),('20000000-0000-0000-0000-000000000001');
INSERT INTO human_identities(id) VALUES('10000000-0000-0000-0000-000000000002');
INSERT INTO human_devices(id,human_identity_id) VALUES('10000000-0000-0000-0000-000000000003','10000000-0000-0000-0000-000000000002');
INSERT INTO company_human_memberships(id,company_id,human_identity_id) VALUES('10000000-0000-0000-0000-000000000004','10000000-0000-0000-0000-000000000001','10000000-0000-0000-0000-000000000002');
INSERT INTO company_device_authorizations(id,company_id,membership_id,device_id) VALUES('10000000-0000-0000-0000-000000000005','10000000-0000-0000-0000-000000000001','10000000-0000-0000-0000-000000000004','10000000-0000-0000-0000-000000000003');
INSERT INTO company_principal_tokens(id,company_id,principal_id,principal_kind,device_authorization_id) VALUES('10000000-0000-0000-0000-000000000006','10000000-0000-0000-0000-000000000001','10000000-0000-0000-0000-000000000004','human_membership','10000000-0000-0000-0000-000000000005');
SELECT company_set_tenant_context('10000000-0000-0000-0000-000000000001');
SET LOCAL ROLE hsm_company_runtime;
DO $$BEGIN
IF (SELECT count(*) FROM company_outside_agent_human_authority('10000000-0000-0000-0000-000000000001','10000000-0000-0000-0000-000000000006'))<>1 THEN RAISE EXCEPTION 'active human owner must authorize with runtime privileges';END IF;
IF (SELECT count(*) FROM company_outside_agent_human_authority('20000000-0000-0000-0000-000000000001','10000000-0000-0000-0000-000000000006'))<>0 THEN RAISE EXCEPTION 'human authority cannot cross tenants';END IF;
END$$;
INSERT INTO company_outside_agent_requests(id,company_id,bridge_identity,client_id,client_name,redirect_uri,code_challenge,state,resource,device_id)
VALUES('10000000-0000-0000-0000-000000000007','10000000-0000-0000-0000-000000000001','company_agent:bridge','client','Client','http://127.0.0.1/callback',repeat('A',43),'state','https://example.com/mcp','desktop-device');
INSERT INTO company_outside_agent_grants(id,company_id,request_id,bridge_identity,client_id,client_name,resource,device_id,mode,project_ids,membership_id,membership_version,device_authorization_id,device_authorization_version,human_identity_epoch,human_device_epoch)
VALUES('10000000-0000-0000-0000-000000000008','10000000-0000-0000-0000-000000000001','10000000-0000-0000-0000-000000000007','company_agent:bridge','client','Client','https://example.com/mcp','desktop-device','read_only','{}','10000000-0000-0000-0000-000000000004',1,'10000000-0000-0000-0000-000000000005',1,1,1);
DO $$BEGIN IF NOT company_outside_agent_grant_is_live('10000000-0000-0000-0000-000000000001','10000000-0000-0000-0000-000000000008') THEN RAISE EXCEPTION 'live grant must resolve';END IF;END$$;
SELECT company_set_tenant_context('20000000-0000-0000-0000-000000000001');
DO $$BEGIN IF EXISTS(SELECT 1 FROM company_outside_agent_grants) THEN RAISE EXCEPTION 'RLS leaked other company grants';END IF;END$$;
SELECT company_set_tenant_context('10000000-0000-0000-0000-000000000001');
RESET ROLE;
UPDATE company_human_memberships SET status='suspended' WHERE id='10000000-0000-0000-0000-000000000004';
UPDATE company_human_memberships SET status='active' WHERE id='10000000-0000-0000-0000-000000000004';
SET LOCAL ROLE hsm_company_runtime;
DO $$BEGIN
IF company_outside_agent_grant_is_live('10000000-0000-0000-0000-000000000001','10000000-0000-0000-0000-000000000008') THEN RAISE EXCEPTION 'reactivation revived revoked grant';END IF;
IF NOT EXISTS(SELECT 1 FROM company_outside_agent_grants WHERE revoked_at IS NOT NULL) THEN RAISE EXCEPTION 'membership lapse must durably revoke';END IF;
END$$;
ROLLBACK;
\echo outside-agent SQL contracts passed
