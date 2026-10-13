#!/usr/bin/env bash
# Fetch Yahoo chart data (unofficial endpoint) into <data-dir>/yf/ for the session-gap research scripts.
# Usage: scripts/research/fetch_yahoo.sh <data-dir>
set -euo pipefail
D="$1"; mkdir -p "$D/yf"
for t in NVDA META AAPL AMZN GOOGL MSFT TSLA PLTR AMD NFLX AVGO HIMS COIN MSTR SPY QQQ USO GLD SLV MU ORCL CRM INTC SMCI SHOP SNAP GME; do
  curl -sf --max-time 25 -A 'Mozilla/5.0' "https://query1.finance.yahoo.com/v8/finance/chart/$t?interval=1h&range=730d&includePrePost=true" -o "$D/yf/$t.json"
  sleep 1.5
done
for t in ES=F NQ=F CL=F; do
  curl -sf --max-time 25 -A 'Mozilla/5.0' "https://query1.finance.yahoo.com/v8/finance/chart/$t?interval=15m&range=60d&includePrePost=true" -o "$D/yf/fut_$t.json"
  sleep 1.5
done
