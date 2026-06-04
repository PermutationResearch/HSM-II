#!/usr/bin/env bash
# Print the canonical Company OS truth manifest and verify referenced files exist.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
MANIFEST="$ROOT/config/company-os-truth.json"

if [[ ! -f "$MANIFEST" ]]; then
  echo "error: missing $MANIFEST" >&2
  exit 1
fi

echo "Company OS truth manifest"
echo "  file: config/company-os-truth.json"

if command -v node >/dev/null 2>&1; then
  node - "$MANIFEST" "$ROOT" <<'NODE'
const fs = require("fs");
const manifestPath = process.argv[2];
const root = process.argv[3];
const m = JSON.parse(fs.readFileSync(manifestPath, "utf8"));
console.log(`  name: ${m.name}`);
console.log(`  command: ${m.canonical_command}`);
console.log(`  default: ${m.default_profile.provider} / ${m.default_profile.model} / ${m.default_profile.worker_backend}`);
console.log(`  mandatory components: ${m.mandatory_components.length}`);
console.log(`  optional components: ${m.optional_components.length}`);
console.log(`  known gaps: ${m.known_gaps.length}`);
let missing = [];
for (const file of m.canonical_docs || []) {
  if (!fs.existsSync(`${root}/${file}`)) missing.push(file);
}
for (const c of [...(m.mandatory_components || [])]) {
  for (const entry of c.entrypoints || []) {
    if (/^https?:\/\//.test(entry) || /^[A-Z0-9_]+$/.test(entry)) continue;
    if (!fs.existsSync(`${root}/${entry}`)) missing.push(`${c.id}: ${entry}`);
  }
}
if (missing.length) {
  console.log("  missing references:");
  for (const item of missing) console.log(`    - ${item}`);
  process.exitCode = 1;
} else {
  console.log("  references: ok");
}
NODE
else
  echo "  node: unavailable; showing raw manifest"
  sed -n '1,220p' "$MANIFEST"
fi
