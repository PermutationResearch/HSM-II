#!/usr/bin/env bash
# One-shot, idempotent setup of OpenSearch Dashboards for the Company OS
# Agent Traces view: workspace (Observability use case), a data source for
# the local cluster set as the workspace default, and the traces dataset
# over otel-v1-apm-span* with endTime as the time field.
#
# Local-dev overlay only (security disabled, no auth). Re-running is safe:
# every object is looked up by name/title before it is created.
#
#   bash scripts/observability-dashboards-bootstrap.sh
#   DASHBOARDS_URL=http://127.0.0.1:5601 OPENSEARCH_INTERNAL_URL=http://opensearch:9200 bash scripts/observability-dashboards-bootstrap.sh
set -euo pipefail
DB="${DASHBOARDS_URL:-http://127.0.0.1:5601}"
OS_INTERNAL="${OPENSEARCH_INTERNAL_URL:-http://opensearch:9200}"   # as seen from the Dashboards container
WS_NAME="${COMPANY_OS_WORKSPACE_NAME:-Company OS}"
DS_ID="${COMPANY_OS_DATA_SOURCE_ID:-company-os-local}"
DS_TITLE="${COMPANY_OS_DATA_SOURCE_TITLE:-Company OS local}"
DATASET_TITLE="otel-v1-apm-span*"
DATASET_NAME="${COMPANY_OS_DATASET_NAME:-Company OS spans}"
H=(-H 'osd-xsrf: true' -H 'content-type: application/json')

py() { python3 -c "$1"; }
curl -fsS "$DB/api/status" >/dev/null || { echo "Dashboards not reachable at $DB" >&2; exit 1; }

# 1. workspace
WS_ID="$(curl -fsS -X POST "$DB/api/workspaces/_list" "${H[@]}" -d '{}' \
  | py "import sys,json; ws=[w for w in json.load(sys.stdin)['result']['workspaces'] if w['name']==\"$WS_NAME\"]; print(ws[0]['id'] if ws else '')")"
if [[ -z "$WS_ID" ]]; then
  WS_ID="$(curl -fsS -X POST "$DB/api/workspaces" "${H[@]}" \
    -d "{\"attributes\":{\"name\":\"$WS_NAME\",\"description\":\"Company OS agent traces (ledger projection)\",\"features\":[\"use-case-observability\"]}}" \
    | py "import sys,json; print(json.load(sys.stdin)['result']['id'])")"
  echo "workspace created: $WS_ID"
else
  echo "workspace present: $WS_ID"
fi

# 2. data source (local cluster, no auth), associated with the workspace
if ! curl -fsS "$DB/api/saved_objects/data-source/$DS_ID" >/dev/null 2>&1; then
  curl -fsS -X POST "$DB/api/saved_objects/data-source/$DS_ID" "${H[@]}" \
    -d "{\"attributes\":{\"title\":\"$DS_TITLE\",\"description\":\"local single-node cluster (security disabled)\",\"endpoint\":\"$OS_INTERNAL\",\"auth\":{\"type\":\"no_auth\"}}}" >/dev/null
  echo "data source created: $DS_ID"
else
  echo "data source present: $DS_ID"
fi
curl -fsS -X POST "$DB/api/workspaces/_associate" "${H[@]}" \
  -d "{\"workspaceId\":\"$WS_ID\",\"savedObjects\":[{\"id\":\"$DS_ID\",\"type\":\"data-source\"}]}" >/dev/null
echo "data source associated with workspace"

# 3. traces dataset (an index-pattern with signalType=traces bound to the data source)
DATASET_ID="$(curl -fsS "$DB/w/$WS_ID/api/saved_objects/_find?type=index-pattern&per_page=100" \
  | py "import sys,json; o=[o for o in json.load(sys.stdin)['saved_objects'] if o['attributes'].get('title')==\"$DATASET_TITLE\"]; print(o[0]['id'] if o else '')")"
if [[ -z "$DATASET_ID" ]]; then
  DATASET_ID="${DS_ID}_company-os-spans"
  curl -fsS -X POST "$DB/w/$WS_ID/api/saved_objects/index-pattern/$DATASET_ID" "${H[@]}" \
    -d "{\"attributes\":{\"title\":\"$DATASET_TITLE\",\"displayName\":\"$DATASET_NAME\",\"signalType\":\"traces\",\"timeFieldName\":\"endTime\"},\"references\":[{\"id\":\"$DS_ID\",\"type\":\"data-source\",\"name\":\"dataSource\"}]}" >/dev/null
  echo "dataset created: $DATASET_ID"
else
  echo "dataset present: $DATASET_ID"
fi

# 4. workspace defaults so the Agent Traces app opens on the right data
# (the workspace PUT rejects uiSettings; the workspace-scoped settings API is the seam the UI uses)
curl -fsS -X POST "$DB/w/$WS_ID/api/opensearch-dashboards/settings" "${H[@]}" \
  -d "{\"changes\":{\"defaultDataSource\":\"$DS_ID\",\"defaultIndex\":\"$DATASET_ID\"}}" >/dev/null \
  && echo "workspace defaults set (data source $DS_ID, dataset $DATASET_ID)" \
  || echo "warning: could not set workspace defaults (set the default data source in the UI)"

echo "open: $DB/w/$WS_ID/app/agentTraces/traces"
