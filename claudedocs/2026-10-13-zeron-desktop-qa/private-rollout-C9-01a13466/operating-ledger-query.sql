-- Read-only inspection; do not apply migrations or elevate role on failure.
BEGIN READ ONLY;
SELECT current_user AS login_role,
       current_database() AS database_name,
       inet_server_addr()::text AS server_address,
       inet_server_port() AS server_port,
       current_setting('transaction_read_only') AS transaction_read_only;
SELECT version::text AS version, description, success,
       encode(checksum, 'hex') AS checksum
FROM public._sqlx_migrations
ORDER BY version;
ROLLBACK;
