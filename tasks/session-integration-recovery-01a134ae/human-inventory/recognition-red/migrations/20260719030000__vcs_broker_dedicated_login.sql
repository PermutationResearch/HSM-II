-- The operating-system VCS broker must never connect with the Company OS
-- owner/admin login. Password rotation is an explicit operator action; this
-- migration creates the login locked (NULL password) and grants only the
-- narrow NOLOGIN broker role.
--
-- Roles live in cluster-shared catalogs (pg_authid / pg_auth_members) while
-- this migration runs once per DATABASE — including every ephemeral
-- #[sqlx::test] database, concurrently. An unconditional ALTER ROLE rewrites
-- the shared pg_authid tuple even when nothing changes, and concurrent
-- rewrites fail with XX000 "tuple concurrently updated" (that was a standing
-- parallel-test flake). Every shared-catalog write below is therefore
-- conditional — the steady state performs no writes at all — and the rare
-- first-configuration race is absorbed by a bounded retry.
DO $$
DECLARE
    attempts integer := 0;
BEGIN
    LOOP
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

            -- Re-assert attributes only on drift; ALTER ROLE always writes.
            IF EXISTS (
                SELECT 1 FROM pg_roles
                WHERE rolname = 'hsm_vcs_broker_login'
                  AND NOT (rolcanlogin
                           AND NOT rolinherit
                           AND NOT rolsuper
                           AND NOT rolcreatedb
                           AND NOT rolcreaterole
                           AND NOT rolreplication
                           AND NOT rolbypassrls
                           AND rolconnlimit = 4)
            ) THEN
                ALTER ROLE hsm_vcs_broker_login
                    LOGIN
                    NOINHERIT
                    NOSUPERUSER
                    NOCREATEDB
                    NOCREATEROLE
                    NOREPLICATION
                    NOBYPASSRLS
                    CONNECTION LIMIT 4;
            END IF;

            -- Revoke only when a forbidden membership actually exists, so the
            -- steady state issues no shared-catalog statement at all.
            IF EXISTS (
                SELECT 1
                  FROM pg_auth_members membership
                  JOIN pg_roles granted ON granted.oid = membership.roleid
                  JOIN pg_roles member ON member.oid = membership.member
                 WHERE member.rolname = 'hsm_vcs_broker_login'
                   AND granted.rolname IN
                       ('hsm_admin', 'hsm_vcs_ledger_owner', 'hsm_vcs_ledger_client')
            ) THEN
                REVOKE hsm_admin FROM hsm_vcs_broker_login;
                REVOKE hsm_vcs_ledger_owner FROM hsm_vcs_broker_login;
                REVOKE hsm_vcs_ledger_client FROM hsm_vcs_broker_login;
            END IF;

            IF NOT EXISTS (
                SELECT 1
                  FROM pg_auth_members membership
                  JOIN pg_roles granted ON granted.oid = membership.roleid
                  JOIN pg_roles member ON member.oid = membership.member
                 WHERE member.rolname = 'hsm_vcs_broker_login'
                   AND granted.rolname = 'hsm_vcs_broker'
            ) THEN
                GRANT hsm_vcs_broker TO hsm_vcs_broker_login;
            END IF;

            EXIT;
        EXCEPTION
            WHEN internal_error OR duplicate_object OR unique_violation THEN
                -- Another database's copy of this migration touched the same
                -- shared catalog tuple first. Back off briefly and re-check;
                -- the conditions above then see the winner's work and skip.
                attempts := attempts + 1;
                IF attempts >= 5 THEN
                    RAISE;
                END IF;
                PERFORM pg_sleep(0.05 * attempts);
        END;
    END LOOP;
END
$$;
