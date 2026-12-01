#!/usr/bin/env bash
# Local research telemetry: Prometheus (:9090), Grafana (:3030) and the research workspace with its metrics listener (:9464).
# Config is in config/research-telemetry/; data, logs and the generated Grafana admin password are kept in
# $MARKET_DESK_HOME/telemetry (default ~/.market-desk/telemetry), never in the repo.
#   bash scripts/research-telemetry.sh prometheus|grafana|workspace
set -euo pipefail
repo="$(cd "$(dirname "$0")/.." && pwd)"
config="$repo/config/research-telemetry"
home="${MARKET_DESK_HOME:-$HOME/.market-desk}/telemetry"
mkdir -p -m 700 "$home"

case "${1:-}" in
  prometheus)
    mkdir -p -m 700 "$home/prometheus"
    exec prometheus --config.file="$config/prometheus.yml" --storage.tsdb.path="$home/prometheus" \
      --web.listen-address=127.0.0.1:9090 --storage.tsdb.retention.time=30d --storage.tsdb.retention.size=1GB
    ;;
  grafana)
    mkdir -p -m 700 "$home/grafana/data" "$home/grafana/logs" "$home/grafana/plugins"
    pw="$home/grafana-admin-password"
    if [[ ! -s "$pw" ]]; then (umask 077; openssl rand -hex 18 >"$pw"); fi
    prefix="$(brew --prefix grafana)"
    export RESEARCH_TELEMETRY_CONFIG="$config"
    export GF_SERVER_HTTP_ADDR=127.0.0.1 GF_SERVER_HTTP_PORT=3030
    export GF_PATHS_DATA="$home/grafana/data" GF_PATHS_LOGS="$home/grafana/logs" GF_PATHS_PLUGINS="$home/grafana/plugins"
    export GF_PATHS_PROVISIONING="$config/grafana/provisioning"
    # Read only when Grafana creates its database; a later change goes through the API or `grafana cli admin reset-admin-password`.
    GF_SECURITY_ADMIN_PASSWORD="$(cat "$pw")"; export GF_SECURITY_ADMIN_USER=admin GF_SECURITY_ADMIN_PASSWORD
    # Grafana 13 ships the Prometheus datasource as a preinstalled plugin, so plugin preinstall stays on.
    export GF_ANALYTICS_REPORTING_ENABLED=false GF_ANALYTICS_CHECK_FOR_UPDATES=false GF_ANALYTICS_CHECK_FOR_PLUGIN_UPDATES=false
    exec grafana server --homepath "$prefix/share/grafana" --config "$prefix/share/grafana/conf/defaults.ini"
    ;;
  workspace)
    cd "$repo/web/market-desk"
    # Background loops off: another workspace may already run them against the same research home.
    export RESEARCH_METRICS_PORT="${RESEARCH_METRICS_PORT:-9464}" RESEARCH_WORKSPACE_PORT="${RESEARCH_WORKSPACE_PORT:-4319}"
    export RESEARCH_FLOW_SCREENER="${RESEARCH_FLOW_SCREENER:-0}" RESEARCH_DREAM="${RESEARCH_DREAM:-0}" RESEARCH_WARM_KALSHI="${RESEARCH_WARM_KALSHI:-0}"
    exec node research/local-workspace-server.mjs
    ;;
  *) echo "usage: $0 prometheus|grafana|workspace" >&2; exit 2 ;;
esac
