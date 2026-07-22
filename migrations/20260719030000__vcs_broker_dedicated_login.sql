-- The operating-system VCS broker must never connect with the Company OS
-- owner/admin login. Password rotation is an explicit operator action; this
-- migration creates the login locked (NULL password) and grants only the
-- narrow NOLOGIN broker role.
DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_roles WHERE rolname = 'hsm_vcs_broker_login'
    ) THEN
        CREATE ROLE hsm_vcs_broker_login
            LOGIN
            NOINHERIT
            NOSUPERUSER
            NOCREATEDB
            NOCREATEROLE
            NOREPLICATION
            NOBYPASSRLS
            CONNECTION LIMIT 4
            PASSWORD NULL;
    END IF;
END
$$;

ALTER ROLE hsm_vcs_broker_login
    LOGIN
    NOINHERIT
    NOSUPERUSER
    NOCREATEDB
    NOCREATEROLE
    NOREPLICATION
    NOBYPASSRLS
    CONNECTION LIMIT 4;

REVOKE hsm_admin FROM hsm_vcs_broker_login;
REVOKE hsm_vcs_ledger_owner FROM hsm_vcs_broker_login;
REVOKE hsm_vcs_ledger_client FROM hsm_vcs_broker_login;
GRANT hsm_vcs_broker TO hsm_vcs_broker_login;
