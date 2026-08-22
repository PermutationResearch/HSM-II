# HSM-II Company OS Deployment Guide

This repository has one supported Compose deployment: the pull-only Company OS
stack at `docker-compose.company-os.yml`. It runs Postgres, a one-shot role
bootstrap, the API, and the operator console. The old `infrastructure/docker`
Compose file was retired because its build context, ports, healthcheck, and
optional sidecars did not match the current runtime.

## Prerequisites

- Docker Engine with Docker Compose v2.
- A reachable Docker daemon.
- Enough disk for the published image and the Postgres data volume.

No source compilation is required for a normal install. A model-provider key is
optional for the first start; without one, the console can run in degraded mode
but agents cannot execute model-backed work.

## Install the published stack

The installer generates per-install credentials, writes a mode-0600 `.env`,
pulls the published image, starts the dependency chain, and verifies the API:

```bash
bash install.sh
```

Useful options:

```bash
bash install.sh --no-open
bash install.sh --dir "$HOME/.hsm-ii" --image ghcr.io/permutationresearch/company-os:latest
bash install.sh --uninstall
```

The installer keeps data volumes when uninstalling. Remove volumes only after
an explicit backup and retention decision.

## Endpoints and health

Published ports are loopback-only by default:

- Console: <http://127.0.0.1:3050>
- API health: <http://127.0.0.1:3847/api/company/health>
- Postgres: `127.0.0.1:55432` for local administrative access

Check the dependency graph and both operator-facing surfaces with:

```bash
docker compose -f docker-compose.company-os.yml ps
curl --fail http://127.0.0.1:3847/api/company/health
curl --fail http://127.0.0.1:3050/
```

The expected order is Postgres healthy, `bootstrap` completed successfully,
the API healthy, and then the console running. The API health response must
show that Postgres is configured and reachable; a bare HTTP 200 is not enough.

## Run Compose directly

`docker-compose.company-os.yml` intentionally has no `build:` section. It is a
pull-only operator path, so a failed image pull cannot silently turn into a
long source build:

```bash
docker compose -f docker-compose.company-os.yml up -d
docker compose -f docker-compose.company-os.yml logs -f api
docker compose -f docker-compose.company-os.yml down
```

Direct use requires the same required variables written by `install.sh`,
including the Postgres superuser password, six lane passwords, and the API
token. Keep that file outside version control with mode 0600.

## Build locally

Local source builds are an explicit developer operation. The override uses the
repository root as its build context and produces the same runtime image used
by `api` and `console`:

```bash
COMPANY_OS_IMAGE=company-os:local \
  docker compose -f docker-compose.company-os.yml \
  -f docker-compose.build.yml build

COMPANY_OS_IMAGE=company-os:local \
  docker compose -f docker-compose.company-os.yml \
  -f docker-compose.build.yml up -d
```

The multi-stage Dockerfile builds the Next.js standalone console and the
`hsm_console` binary, then runs both as the non-root `hsm` user under `tini`.

## Configuration

The installer writes the following operational settings to `.env`:

- `COMPANY_OS_IMAGE` — published or locally built runtime image.
- `COMPANY_OS_API_PORT`, `COMPANY_OS_CONSOLE_PORT`, `COMPANY_OS_POSTGRES_PORT` —
  host bindings; defaults are 3847, 3050, and 55432.
- `OPENROUTER_API_KEY` and `DEFAULT_LLM_MODEL` — optional model execution
  configuration.
- `HSM_COMPANY_OS_ALLOW_DEGRADED` — permits startup without a model provider.

Database authority is split across separate migration, runtime, executor,
reconciler, read-only, and VCS-broker login lanes. Do not replace them with a
single shared connection string.

## Operations

```bash
docker compose -f docker-compose.company-os.yml ps
docker compose -f docker-compose.company-os.yml logs --tail 200 api
docker compose -f docker-compose.company-os.yml restart api
docker compose -f docker-compose.company-os.yml pull
docker compose -f docker-compose.company-os.yml up -d
```

The canonical stack does not declare arbitrary CPU or memory limits. Apply
resource quotas in the host, container platform, or orchestration layer that
owns the deployment instead of maintaining a second Compose resource profile.

For backups, snapshot the Postgres volume using the platform's supported
Postgres backup procedure and retain the generated `.env` credentials in the
same protected recovery process. Do not print the connection URLs in logs or
commit them to the repository.

## Security boundaries

- Host ports are bound to `127.0.0.1` by default.
- Credentials are generated per install and kept in a mode-0600 file.
- The API and console run as the non-root `hsm` user in the runtime image.
- `tini` forwards signals and reaps child processes.
- The API cannot start before the role bootstrap completes, and the console
  cannot start before the API healthcheck passes.
- Optional provider and monitoring services are not bundled into the canonical
  stack. Add them as separately reviewed infrastructure when required.

## Troubleshooting

If Docker is installed but the daemon is unavailable, start Docker Desktop or
Colima and rerun the installer. If the API is not healthy, inspect the owned
stack without broad cleanup:

```bash
docker compose -f docker-compose.company-os.yml ps
docker compose -f docker-compose.company-os.yml logs --tail 200 postgres bootstrap api
```

Do not run `down -v` unless deleting the database and application volumes is
intentional and backed up.
