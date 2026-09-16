#!/usr/bin/env bash
# Install the Company OS span index template into the local OpenSearch overlay
# and (re)create the write index Data Prepper expects behind the
# `otel-v1-apm-span` alias. Idempotent. Local-dev overlay only (no auth).
#
#   bash scripts/observability-opensearch-bootstrap.sh            # template + index
#   OPENSEARCH_URL=http://127.0.0.1:9200 bash scripts/observability-opensearch-bootstrap.sh
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OS="${OPENSEARCH_URL:-http://127.0.0.1:9200}"
curl -fsS "$OS/_cluster/health" >/dev/null || { echo "OpenSearch not reachable at $OS" >&2; exit 1; }
curl -fsS -X PUT "$OS/_index_template/company-os-otel-span" \
  -H 'content-type: application/json' \
  --data-binary @"$ROOT/config/observability/opensearch/otel-span-index-template.json" >/dev/null
echo "template company-os-otel-span installed"
if ! curl -fsS "$OS/_alias/otel-v1-apm-span" >/dev/null 2>&1; then
  curl -fsS -X PUT "$OS/otel-v1-apm-span-000001" -H 'content-type: application/json' \
    -d '{"aliases":{"otel-v1-apm-span":{"is_write_index":true}}}' >/dev/null
  echo "index otel-v1-apm-span-000001 created behind alias otel-v1-apm-span"
else
  echo "alias otel-v1-apm-span already present"
fi
curl -fsS -X PUT "$OS/otel-v1-apm-span-*/_mapping" \
  -H 'content-type: application/json' \
  --data-binary @"$ROOT/config/observability/opensearch/otel-span-eval-mapping.json" >/dev/null
echo "eval attribute mapping installed on span indexes"
