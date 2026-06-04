#!/usr/bin/env bash
# Fail CI if company_os bypasses memory_arbitrator with raw INSERT INTO company_memory_entries.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
ALLOW="src/company_os/memory_arbitrator.rs"
VIOLATIONS=0
while IFS= read -r -d '' f; do
  rel="${f#"$ROOT"/}"
  if [[ "$rel" == "$ALLOW" ]]; then
    continue
  fi
  if rg -q 'INSERT INTO company_memory_entries' "$f"; then
    echo "FORBIDDEN raw memory INSERT: $rel (use memory_arbitrator::write_memory)"
    VIOLATIONS=$((VIOLATIONS + 1))
  fi
done < <(find "$ROOT/src/company_os" -name '*.rs' -print0)

if [[ "$VIOLATIONS" -gt 0 ]]; then
  exit 1
fi
echo "OK: no forbidden company_memory_entries INSERT outside memory_arbitrator.rs"
