#!/usr/bin/env bash
# Read-only proof against an installed secured Compose stack. Never prints keys
# or the resolved Compose environment. A completed agent task is a separate gate.
set -euo pipefail

if [[ $# != 2 || "$1" != "--dir" ]]; then
  echo "usage: bash scripts/company-os-credential-boundary-proof.sh --dir INSTALL_DIRECTORY" >&2
  exit 2
fi
install_dir="$2"
[[ -f "$install_dir/.env" && -f "$install_dir/docker-compose.credential-gateway.yml" ]] || {
  echo "error: secured installation configuration is missing" >&2
  exit 1
}

compose() (
  # Compose gives the caller's shell precedence over --env-file. A proof must
  # inspect the saved installation, including its exact secret sources/token.
  while IFS='=' read -r key _; do
    if [[ "$key" =~ ^[A-Z_][A-Z0-9_]*$ ]]; then unset "$key"; fi
  done < "$install_dir/.env"
  unset COMPANY_OS_POSTGRES_IMAGE RUST_LOG HSM_COMPANY_OS_ALLOW_IMAGE_MIGRATIONS
  unset HSM_COMPANY_LLM_MAX_CONCURRENT
  docker compose --project-directory "$install_dir" \
    --env-file "$install_dir/.env" \
    -f "$install_dir/docker-compose.company-os.yml" \
    -f "$install_dir/docker-compose.credential-gateway.yml" "$@"
)

# Read only the exact supported network and port projections from the daemon.
# The full container environment contains infrastructure credentials.
gateway_id="$(compose ps -q credential-gateway)"
api_id="$(compose ps -q api)"
[[ -n "$gateway_id" && -n "$api_id" ]] || {
  echo "error: API and credential gateway must both be running" >&2
  exit 1
}
gateway_ports="$(docker inspect --format '{{json .NetworkSettings.Ports}}' "$gateway_id")"
printf '%s' "$gateway_ports" | compose exec -T api node --input-type=module -e '
let input = "";
for await (const chunk of process.stdin) input += chunk;
const ports = JSON.parse(input);
if (ports && Object.values(ports).some(value => value && value.length)) {
  throw new Error("credential gateway must have no published ports");
}
console.log("PASS gateway has no published ports");
'

api_networks="$(docker inspect --format '{{range .NetworkSettings.Networks}}{{println .NetworkID}}{{end}}' "$api_id")"
[[ -n "$api_networks" ]] || { echo "error: API has no verifiable network" >&2; exit 1; }
while IFS= read -r network_id; do
  [[ -n "$network_id" ]] || continue
  [[ "$(docker network inspect --format '{{.Internal}}' "$network_id")" == "true" ]] || {
    echo "error: API is attached to a non-internal Docker network" >&2
    exit 1
  }
done <<< "$api_networks"
echo "PASS every API network is internal"

# The only secret sources must be the files in this installation. Compare
# paths without reading credential contents or printing resolved environments.
expected_secrets="$(cd "$install_dir/secrets" && pwd -P)"
gateway_mounts="$(docker inspect --format '{{json .Mounts}}' "$gateway_id")"
printf '%s' "$gateway_mounts" | compose exec -T api node --input-type=module -e '
let input = "";
for await (const chunk of process.stdin) input += chunk;
const mounts = JSON.parse(input);
const directory = process.argv[1];
// Desktop daemons may expose their host-filesystem mount prefix in inspect.
const hostSource = source => source
  .replace(/^\/host_mnt(?=\/)/, "")
  .replace(/^\/run\/desktop\/mnt\/host(?=\/)/, "");
for (const name of ["openrouter-key", "gateway-token"]) {
  const matching = mounts.filter(mount => mount.Destination === `/run/secrets/${name}`);
  if (matching.length !== 1 || matching[0].Type !== "bind" || matching[0].RW !== false ||
      hostSource(matching[0].Source) !== `${directory}/${name}`) {
    throw new Error("gateway secret mount does not match the saved installation");
  }
}
if (mounts.length !== 2) throw new Error("gateway must have exactly its two credential mounts");
console.log("PASS gateway uses only this installation’s read-only credential files");
' "$expected_secrets"

docker inspect --format '{{json .Mounts}}' "$api_id" |
  compose exec -T api node --input-type=module -e '
let input = "";
for await (const chunk of process.stdin) input += chunk;
const mounts = JSON.parse(input);
if (mounts.some(mount => mount.Type === "bind" || mount.Destination.startsWith("/run/secrets"))) {
  throw new Error("secured API must use named data volumes without host or secret bind mounts");
}
console.log("PASS API has no host or secret bind mounts");
'

# This probe runs as the API container user. It reports only fixed assertions.
compose exec -T api node --input-type=module - <<'NODE'
import assert from 'node:assert/strict';
import { existsSync } from 'node:fs';
const expected = 'http://credential-gateway:3850/api/v1';
assert.equal(process.env.HSM_CREDENTIAL_BOUNDARY, 'openrouter-gateway-v1');
assert.equal(process.env.COMPANY_OS_PROFILE, 'full');
assert.equal(process.env.HSM_COMPANY_OS_COMPANION, '0');
assert.equal(process.env.HSM_OPTIONAL_BACKGROUND_WORKERS, '0');
assert.equal(process.env.HSM_MEMORY_EMBED_ENABLED, '0');
assert.equal(process.env.HSM_COMPANY_OS_ALLOW_DEGRADED, '0');
assert.equal(process.env.OPENROUTER_BASE_URL, expected);
assert.equal(process.env.OPENROUTER_API_BASE, expected);
assert.match(process.env.OPENROUTER_API_KEY ?? '', /^hsmgw_[0-9a-f]{48}$/);
assert.equal(process.env.HSM_CREDENTIAL_GATEWAY_KEY_FILE, undefined);
for (const path of ['/var/run/docker.sock', '/run/secrets/openrouter-key', '/run/secrets/openrouter_key']) {
  assert.equal(existsSync(path), false, 'API must not mount a provider key or Docker socket');
}
const health = await fetch('http://127.0.0.1:3847/api/company/health', {
  signal: AbortSignal.timeout(10_000),
});
assert.equal(health.status, 200, 'Company OS health must answer');
const status = await health.json();
assert.equal(status.postgres_configured, true, 'Postgres must be configured');
assert.equal(status.postgres_ok, true, 'Postgres must be reachable');
const boundaryHealth = await fetch('http://127.0.0.1:3847/api/health', {
  signal: AbortSignal.timeout(10_000),
});
assert.equal(boundaryHealth.status, 200, 'runtime health must answer');
const boundaryStatus = await boundaryHealth.json();
assert.equal(boundaryStatus.credential_boundary, 'openrouter-gateway-v1', 'running binary must enforce the boundary');
assert.equal(boundaryStatus.credential_boundary_valid, true, 'runtime boundary configuration must be valid');
assert.equal(boundaryStatus.credential_boundary_native_worker_backend, 'hsm_native_worker');
console.log('PASS API reports the enforced credential boundary and a healthy ledger');

const gateway = await fetch('http://credential-gateway:3850/health', {
  signal: AbortSignal.timeout(10_000),
});
assert.equal(gateway.status, 200, 'gateway must be healthy');
const rejected = await fetch(`${expected}/models`, {
  signal: AbortSignal.timeout(10_000),
});
assert.equal(rejected.status, 401, 'gateway must reject requests without its local credential');
const authenticated = await fetch(`${expected}/models`, {
  headers: { authorization: `Bearer ${process.env.OPENROUTER_API_KEY}` },
  signal: AbortSignal.timeout(130_000),
});
// A synthetic provider key may receive the generic upstream 502, but its local
// token must pass authentication. Busy/configuration/routing failures fail proof.
assert.ok([200, 502].includes(authenticated.status), 'API token must authenticate with its installed gateway');
await authenticated.arrayBuffer();
console.log('PASS gateway is private, rejects missing auth, and accepts the API local token');

// Prove direct TCP connectivity is absent; DNS success/failure is not the gate.
const net = await import('node:net');
for (const host of ['1.1.1.1', '8.8.8.8']) {
  const connected = await new Promise(resolve => {
    const socket = net.connect({ host, port: 443 });
    let settled = false;
    const finish = result => {
      if (settled) return;
      settled = true;
      socket.destroy();
      resolve(result);
    };
    socket.setTimeout(3_000, () => finish(false));
    socket.once('connect', () => finish(true));
    socket.once('error', () => finish(false));
  });
  assert.equal(connected, false, 'API must not have a direct external TCP route');
}
console.log('PASS direct external TCP probes from API were blocked');
console.log('Task completion through the gateway remains a separate release proof.');
NODE
