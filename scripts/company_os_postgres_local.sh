#!/usr/bin/env bash
# Company OS Postgres WITHOUT Docker — uses a local server (e.g. Homebrew postgresql@16).
#
# Prereq:
#   brew install postgresql@16
#   brew services start postgresql@16
#   # Ensure `psql` is on PATH, e.g.:
#   #   echo 'export PATH="/opt/homebrew/opt/postgresql@16/bin:$PATH"' >> ~/.zshrc && source ~/.zshrc
#
# Then from repo root:
#   ./scripts/company_os_postgres_local.sh
#
# Add to repo-root `.env` and restart hsm_console:
#   HSM_COMPANY_OS_DATABASE_URL=postgres://hsm:hsm@127.0.0.1:5432/hsm_company_os
#
set -euo pipefail

for pg_prefix in /opt/homebrew/opt/postgresql@16 /usr/local/opt/postgresql@16; do
  if [[ -x "$pg_prefix/bin/psql" ]]; then
    export PATH="$pg_prefix/bin:$PATH"
    break
  fi
done

pgvector_sdk_path() {
  local sdk

  if command -v xcrun &>/dev/null; then
    sdk="$(xcrun --sdk macosx --show-sdk-path 2>/dev/null || true)"
    if [[ -n "$sdk" && -d "$sdk" ]]; then
      printf '%s\n' "$sdk"
      return 0
    fi
  fi

  for sdk in \
    /Library/Developer/CommandLineTools/SDKs/MacOSX.sdk \
    /Applications/Xcode.app/Contents/Developer/Platforms/MacOSX.platform/Developer/SDKs/MacOSX.sdk; do
    if [[ -d "$sdk" ]]; then
      printf '%s\n' "$sdk"
      return 0
    fi
  done

  return 1
}

pg_config_invalid_sysroot() {
  local pg_config_bin="$1"
  local previous="" token

  for token in $("${pg_config_bin}" --ldflags 2>/dev/null || true); do
    if [[ "$previous" == "-isysroot" && ! -d "$token" ]]; then
      printf '%s\n' "$token"
      return 0
    fi
    previous="$token"
  done

  return 1
}

print_pgvector_build_help() {
  local pg_config_bin="$1"
  local sdk_path="$2"
  local invalid_sysroot="${3:-}"

  echo "pgvector is not installed for this local Postgres." >&2
  echo "" >&2
  if [[ -n "$invalid_sysroot" ]]; then
    echo "Detected pg_config linker flags that reference a missing SDK:" >&2
    echo "  $invalid_sysroot" >&2
    echo "" >&2
  fi
  echo "Install pgvector from its source checkout with a valid macOS SDK:" >&2
  echo "" >&2
  echo "  cd /path/to/pgvector" >&2
  echo "  make PG_CONFIG=\"$pg_config_bin\" PG_SYSROOT=\"$sdk_path\" clean" >&2
  echo "  make PG_CONFIG=\"$pg_config_bin\" PG_SYSROOT=\"$sdk_path\"" >&2
  echo "  make PG_CONFIG=\"$pg_config_bin\" PG_SYSROOT=\"$sdk_path\" install" >&2
  echo "" >&2
  echo "Then rerun: $0" >&2
}

install_pgvector_from_source_if_requested() {
  local pg_config_bin="$1"
  local sdk_path="$2"
  local source_dir="${HSM_PGVECTOR_SOURCE_DIR:-}"

  [[ -n "$source_dir" ]] || return 1
  if [[ ! -f "$source_dir/Makefile" || ! -d "$source_dir/src" ]]; then
    echo "HSM_PGVECTOR_SOURCE_DIR does not look like a pgvector source checkout: $source_dir" >&2
    return 1
  fi

  echo "Installing pgvector from $source_dir with PG_SYSROOT=$sdk_path"
  (
    cd "$source_dir"
    make PG_CONFIG="$pg_config_bin" PG_SYSROOT="$sdk_path" clean
    make PG_CONFIG="$pg_config_bin" PG_SYSROOT="$sdk_path"
    make PG_CONFIG="$pg_config_bin" PG_SYSROOT="$sdk_path" install
  )
}

ensure_pgvector_available() {
  local pg_config_bin sdk_path invalid_sysroot

  if [[ "$(psql -d postgres -tAc "SELECT 1 FROM pg_available_extensions WHERE name = 'vector';" 2>/dev/null | tr -d '[:space:]')" == "1" ]]; then
    return 0
  fi

  pg_config_bin="${PG_CONFIG:-}"
  if [[ -z "$pg_config_bin" ]]; then
    pg_config_bin="$(command -v pg_config || true)"
  fi
  if [[ -z "$pg_config_bin" || ! -x "$pg_config_bin" ]]; then
    echo "pgvector is not installed and pg_config was not found on PATH." >&2
    echo "Install Homebrew Postgres or export PG_CONFIG=/path/to/pg_config, then rerun." >&2
    return 1
  fi

  sdk_path="$(pgvector_sdk_path || true)"
  if [[ -z "$sdk_path" ]]; then
    echo "pgvector is not installed and no macOS SDK path could be found." >&2
    echo "Install Xcode Command Line Tools, then rerun: xcode-select --install" >&2
    return 1
  fi

  invalid_sysroot="$(pg_config_invalid_sysroot "$pg_config_bin" || true)"
  if install_pgvector_from_source_if_requested "$pg_config_bin" "$sdk_path"; then
    [[ "$(psql -d postgres -tAc "SELECT 1 FROM pg_available_extensions WHERE name = 'vector';" 2>/dev/null | tr -d '[:space:]')" == "1" ]]
    return $?
  fi

  print_pgvector_build_help "$pg_config_bin" "$sdk_path" "$invalid_sysroot"
  return 1
}

if ! command -v psql &>/dev/null; then
  echo "psql not found. Install and start Postgres, e.g.:" >&2
  echo "  brew install postgresql@16" >&2
  echo "  brew services start postgresql@16" >&2
  echo "  export PATH=\"/opt/homebrew/opt/postgresql@16/bin:\$PATH\"   # Apple Silicon" >&2
  echo "  export PATH=\"/usr/local/opt/postgresql@16/bin:\$PATH\"      # Intel Mac" >&2
  exit 1
fi

DB_PORT="${PGPORT:-5432}"
# Which database to provision. Test harnesses pass hsm_company_os_test so that
# fixture companies never land in the runtime database next to real ones.
DB_NAME="${HSM_COMPANY_OS_DB_NAME:-hsm_company_os}"
if [[ ! "$DB_NAME" =~ ^[A-Za-z_][A-Za-z0-9_]{0,62}$ ]]; then
  echo "Invalid HSM_COMPANY_OS_DB_NAME: expected a PostgreSQL identifier (letters, digits, underscore; max 63 bytes)." >&2
  exit 1
fi
export PGPORT="$DB_PORT"

if ! psql -d postgres -c "SELECT 1" &>/dev/null; then
  echo "Cannot connect to Postgres on port $DB_PORT as your OS user (database 'postgres')." >&2
  echo "Start the service: brew services start postgresql@16" >&2
  exit 1
fi

ensure_pgvector_available

psql -d postgres -v ON_ERROR_STOP=1 <<'SQL'
DO $$
BEGIN
  IF NOT EXISTS (SELECT FROM pg_catalog.pg_roles WHERE rolname = 'hsm') THEN
    CREATE ROLE hsm WITH LOGIN PASSWORD 'hsm';
  ELSE
    ALTER ROLE hsm WITH LOGIN PASSWORD 'hsm';
  END IF;
END
$$;
SQL

if ! psql -d postgres -tAc "SELECT 1 FROM pg_database WHERE datname = '${DB_NAME}'" | grep -q 1; then
  psql -d postgres -v ON_ERROR_STOP=1 -c "CREATE DATABASE ${DB_NAME} OWNER hsm;"
fi

URL="postgres://hsm:hsm@127.0.0.1:${DB_PORT}/${DB_NAME}"
echo ""
echo "Company OS database is ready."
echo "Add to repo-root .env (or export), then restart hsm_console:"
echo ""
echo "  HSM_COMPANY_OS_DATABASE_URL=$URL"
echo ""
