#!/bin/sh
# Monthly AI-history routine. com.hsmii.ai-history-monthly runs it through
# `ai_history_vault.py with`, so the vault is mounted while it runs:
#   1. rebuild ~/AI-History (corpus, search index, memory candidates) from the vault's raw copies;
#   2. mine prompts for every skill you invoked yourself after the agent missed it in the past 31 days.
# No model calls: mine runs without --generate or --judge. Review the result with
# `aihistory optimize review --run misses-YYYY-MM-DD`. See docs/company-os/AI_HISTORY_VAULT.md.
set -eu

vault=${AI_HISTORY_VAULT:-"/Volumes/AI History Vault"}
python=${AIHISTORY_PYTHON:-python3}
kit=${AIHISTORY_KIT:-"$HOME/.hsmii/aihistory"} # holds a copy of ai-history-kit's aihistory/ package
run="misses-$(date +%Y-%m-%d)"

aihistory() {
  "$python" -I -c 'import sys; sys.path.insert(0, sys.argv.pop(1)); from aihistory.cli import main; sys.exit(main(sys.argv[1:]))' \
    "$kit" "$@"
}

if [ -e "$HOME/AI-History/optimize/$run" ]; then
  echo "$run already exists; leaving its labels alone."
  exit 0
fi
echo "== $(date '+%Y-%m-%d %H:%M') rebuild from $vault"
aihistory --from-backup "$vault" run
echo "== $(date '+%Y-%m-%d %H:%M') mine the skills missed in the past 31 days"
aihistory optimize mine --run "$run" --missed-since 31
