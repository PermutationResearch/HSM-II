#!/usr/bin/env bash
# Fail closed when configured pools and reserved capacity exceed PostgreSQL.
set -euo pipefail
M="${HSM_PG_MAX_CONNECTIONS:-300}"; R="${HSM_PG_RESERVED_CONNECTIONS:-10}"; H="${HSM_PG_HEADROOM_CONNECTIONS:-60}"; J="${HSM_PG_FIXED_CONNECTIONS:-20}"
A="${HSM_API_REPLICAS:-2}"; AP="${HSM_API_POOL_SIZE:-32}"; W="${HSM_WORKER_REPLICAS:-4}"; WP="${HSM_WORKER_POOL_SIZE:-12}"
for value in "$M" "$R" "$H" "$J" "$A" "$AP" "$W" "$WP"; do [[ "$value" =~ ^[0-9]+$ ]] || { echo "capacity inputs must be non-negative integers" >&2; exit 2; }; done
(( M > 0 )) || { echo "max_connections must be positive" >&2; exit 1; }
(( R >= 10 )) || { echo "reserved connections $R is below minimum 10" >&2; exit 1; }
(( H >= 20 )) || { echo "headroom $H is below absolute minimum 20" >&2; exit 1; }
(( J >= 1 )) || { echo "fixed connection allowance must reserve at least one connection" >&2; exit 1; }
(( A >= 1 && AP >= 1 )) || { echo "API replicas and pool size must both be at least 1" >&2; exit 1; }
(( W >= 1 && WP >= 1 )) || { echo "worker replicas and pool size must both be at least 1" >&2; exit 1; }
configured_total=$((A * AP + W * WP + J + R + H))
minimum_headroom=$(((M + 4) / 5))
(( H >= minimum_headroom )) || { echo "headroom $H is below 20% minimum $minimum_headroom" >&2; exit 1; }
(( configured_total <= M )) || { echo "configured_total=$configured_total exceeds max_connections=$M" >&2; exit 1; }
echo "PASS: configured_total=$configured_total max_connections=$M remaining=$((M-configured_total))"
