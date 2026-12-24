#!/usr/bin/env bash
# Create the database roles once, in the PostgreSQL service container of a CI job.
#
# Roles belong to the whole server. Tests that each migrate their own database would otherwise
# create the same roles at the same time, and locks held in different databases cannot stop that.
# Running every migration once in a throwaway database creates them first. Each test still
# migrates its own fresh database.
set -euo pipefail
export LC_ALL=C
cd "$(dirname "${BASH_SOURCE[0]}")/.."
: "${POSTGRES_CONTAINER:?the job must name its PostgreSQL service container}"

docker exec "$POSTGRES_CONTAINER" createdb -U hsm _sqlx_test_ci_bootstrap
for migration in migrations/*.sql; do
  printf 'BEGIN;\n'
  cat "$migration"
  printf '\nCOMMIT;\n'
done | docker exec -i "$POSTGRES_CONTAINER" psql -X -q -v ON_ERROR_STOP=1 -U hsm -d _sqlx_test_ci_bootstrap
