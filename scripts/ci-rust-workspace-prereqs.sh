#!/usr/bin/env bash
# Linux prerequisites for the full, locked workspace test run on Actions.
set -euo pipefail
: "${POSTGRES_CONTAINER:?missing job.services.postgres.id}" "${GITHUB_ENV:?}" "${GITHUB_PATH:?}" "${RUNNER_TEMP:?}"
[[ ${DATABASE_URL:-} == postgres://hsm:hsm@127.0.0.1:5432/hsm_ci ]] || {
  echo 'Expected the job-local hsm_ci database' >&2
  exit 2
}

arch=$(uname -m)
case "$arch" in
  x86_64) digest=fce0271158e665ceb82dc66c5eb95b1728649094e9133074f3b5baece345fc08 ;;
  aarch64) digest=80e28f7501c11e50e0ca06cd6a1fa1d982cff9cc59bfe4411a9d36aa501d867e ;;
  *) echo "Unsupported jj architecture $arch" >&2; exit 1 ;;
esac
tools=$(mktemp -d "$RUNNER_TEMP/rust-workspace.XXXXXXXX")

install_packages() {
  # Match the cognitive library job's native document and process tests.
  sudo apt-get update
  sudo apt-get install -y --no-install-recommends \
    poppler-utils img2pdf tesseract-ocr tesseract-ocr-eng bubblewrap socat ripgrep \
    postgresql-16 postgresql-16-pgvector
  test -x /usr/lib/postgresql/16/bin/initdb
  test -r /usr/share/postgresql/16/extension/vector.control
}

install_executor() {
  (cd services/executor && bun install --frozen-lockfile --ignore-scripts)
  node services/executor/scripts/build-linux-sandbox.mjs
  test -x services/executor/dist/hsm-executor-linux-sandbox
  npm ci --ignore-scripts --prefix tools/srt
  test -x tools/srt/node_modules/.bin/srt
}

install_components() {
  rustup component add rust-analyzer rust-src
  rust-analyzer --version
}

install_jj() {
  curl -fsSL "https://github.com/jj-vcs/jj/releases/download/v0.46.0/jj-v0.46.0-$arch-unknown-linux-musl.tar.gz" -o "$tools/jj.tar.gz"
  echo "$digest  $tools/jj.tar.gz" | sha256sum -c -
  tar -xzf "$tools/jj.tar.gz" -C "$tools" ./jj
  "$tools/jj" --version
}

prepare_database() {
  # SQLx runs each test in a fresh DB, but PostgreSQL roles are cluster-wide.
  # Run the migrations serially once so parallel tests never race role creation.
  export LC_ALL=C
  docker exec "$POSTGRES_CONTAINER" createdb -U hsm _sqlx_test_ci_bootstrap
  for migration in migrations/*.sql; do
    printf 'BEGIN;\n'
    cat "$migration"
    printf '\nCOMMIT;\n'
  done | docker exec -i "$POSTGRES_CONTAINER" psql -X -q -v ON_ERROR_STOP=1 -U hsm -d _sqlx_test_ci_bootstrap

  # The dialogue receipt test installs a failure trigger. Give it its own copy
  # of the migrated fixture and a non-inheriting login for SET ROLE.
  docker exec "$POSTGRES_CONTAINER" createdb -U hsm -T _sqlx_test_ci_bootstrap hsm_dialogue_receipts_e2e
  password=$(openssl rand -hex 24)
  echo "::add-mask::$password"
  docker exec -i "$POSTGRES_CONTAINER" psql -X -q -v ON_ERROR_STOP=1 -U hsm -d hsm_dialogue_receipts_e2e <<SQL
CREATE ROLE dialogue_runtime LOGIN NOINHERIT PASSWORD '$password';
GRANT hsm_company_runtime TO dialogue_runtime WITH INHERIT FALSE, SET TRUE;
SQL
  echo "HSM_DIALOGUE_TEST_RUNTIME_URL=postgres://dialogue_runtime:$password@127.0.0.1:5432/hsm_dialogue_receipts_e2e" >> "$GITHUB_ENV"
}

# Each task has separate outputs. Always collect every exit status before
# exposing the tools or starting a build, even when an earlier task fails.
tasks=(install_packages install_executor install_components install_jj prepare_database)
pids=()
for task in "${tasks[@]}"; do
  "$task" &
  pids+=("$!")
done
status=0
for i in "${!pids[@]}"; do
  if ! wait "${pids[$i]}"; then
    echo "::error::Workspace setup failed in ${tasks[$i]}" >&2
    status=1
  fi
done
if (( status )); then exit "$status"; fi

echo "$tools" >> "$GITHUB_PATH"
{
  echo "HSM_TEST_PG_BIN=/usr/lib/postgresql/16/bin"
  # Avoid overlapping the main library and its full test harness during
  # code generation. This controls Cargo builds only, not libtest threads.
  echo "HSM_CARGO_TEST_JOBS=1"
  echo "CARGO_TARGET_${arch^^}_UNKNOWN_LINUX_GNU_RUNNER=bash $PWD/scripts/ci-rust-runner.sh"
  echo "HSM_DIALOGUE_TEST_DATABASE_URL=${DATABASE_URL%/*}/hsm_dialogue_receipts_e2e"
  echo "HSM_RETRIEVAL_ACCEPTANCE_OUTPUT=$tools/retrieval.json"
  echo "HSM_SRT_BIN=$PWD/tools/srt/node_modules/.bin/srt"
} >> "$GITHUB_ENV"
