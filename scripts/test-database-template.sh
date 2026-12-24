#!/usr/bin/env bash
# Gives every #[sqlx::test] a database that already has all the migrations.
#
#   DATABASE_URL=postgres://... bash scripts/test-database-template.sh
#
# sqlx creates one database per test and replays every migration into it. A new
# database is a copy of template1, so this script applies the migrations once
# and makes the result template1. sqlx then finds nothing left to apply.
#
# For a throwaway PostgreSQL server only: it replaces template1, and it refuses
# a server on which any database holds tables. Run it again after changing or
# removing a migration; sqlx applies added ones itself. PSQL names another
# client, for example PSQL="docker exec -i CONTAINER psql".
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
: "${DATABASE_URL:?set DATABASE_URL to the throwaway test server}"
server=${DATABASE_URL%%\?*}
server=${server%/*}
query=
[[ $DATABASE_URL == *\?* ]] && query="?${DATABASE_URL#*\?}"
read -ra psql <<<"${PSQL:-psql}"

# The migrations treat a database with this prefix as a test database.
template=_sqlx_test_template

sql() { # sql DATABASE, with the statements on standard input
  "${psql[@]}" -X -qAt -v ON_ERROR_STOP=1 "$server/$1$query"
}

databases=$(sql postgres <<<"SELECT datname FROM pg_database WHERE datallowconn
  AND datname NOT IN ('template0', 'template1') AND NOT starts_with(datname, '_sqlx_test_')")
while IFS= read -r database; do
  tables=$(sql "$database" <<<"SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
    WHERE c.relkind IN ('r', 'p') AND n.nspname NOT IN ('pg_catalog', 'information_schema', '_sqlx_test')")
  if [[ $tables != 0 ]]; then
    echo "test-database-template: database '$database' holds tables; use a throwaway server" >&2
    exit 1
  fi
done <<<"$databases"

sql postgres <<<"DROP DATABASE IF EXISTS $template;"
sql postgres <<<"CREATE DATABASE $template TEMPLATE template0;"
{
  # The table and rows that sqlx writes, so that it accepts these as applied.
  echo "CREATE TABLE _sqlx_migrations (version bigint PRIMARY KEY, description text NOT NULL,
    installed_on timestamptz NOT NULL DEFAULT now(), success boolean NOT NULL,
    checksum bytea NOT NULL, execution_time bigint NOT NULL);"
  for migration in migrations/*.sql; do
    name=$(basename "$migration" .sql)
    description=${name#*_}
    checksum=$(openssl dgst -sha384 -r "$migration")
    printf 'BEGIN;\n'
    cat "$migration"
    printf "\n;INSERT INTO public._sqlx_migrations VALUES (%s, '%s', now(), true, decode('%s', 'hex'), 0);\nCOMMIT;\n" \
      "${name%%_*}" "${description//_/ }" "${checksum%% *}"
  done
} | sql "$template" >/dev/null

sql postgres <<<"ALTER DATABASE template1 IS_TEMPLATE false;"
sql postgres <<<"DROP DATABASE template1;"
sql postgres <<<"ALTER DATABASE $template RENAME TO template1;"
sql postgres <<<"ALTER DATABASE template1 IS_TEMPLATE true;"
echo "test-database-template: new databases start with $(sql template1 <<<"SELECT count(*) FROM _sqlx_migrations") migrations"
