#!/usr/bin/env bash
# Local CPU backend for the Ollama lane on an otherwise empty Linux runner.
# The configured external server path never invokes this script.
set -euo pipefail
mode=${1:-}
[[ "$mode" == probe || "$mode" == start ]] || { echo "expected probe or start" >&2; exit 2; }
[[ $(uname -sm) == 'Linux x86_64' ]] || { echo 'local Ollama requires Linux x86_64' >&2; exit 1; }
[[ ${OLLAMA_URL:-} == http://127.0.0.1:11434 ]] || { echo 'expected the local Ollama URL' >&2; exit 1; }

work=$(mktemp -d "${RUNNER_TEMP:?}/ci-ollama.XXXXXXXX")
pid=
cleanup() {
  if [[ -n "$pid" ]]; then
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  fi
  rm -rf -- "$work"
}
trap cleanup EXIT
cd "$work"
curl --fail --silent --show-error --location --max-time 45 \
  https://github.com/ollama/ollama/releases/download/v0.40.26/ollama-linux-amd64.tar.zst -o release.tar.zst
echo 'af4d3fd9162092b20626fcf1c28903d45fffe4b32a58a10343121467122a802d  release.tar.zst' | sha256sum -c -
tar --zstd -xf release.tar.zst --exclude='*cuda*' --exclude='*vulkan*' --exclude='*rocm*'
rm release.tar.zst
export OLLAMA_HOST=127.0.0.1:11434 OLLAMA_NO_CLOUD=1 HOME="$work" OLLAMA_MODELS="$work/models"
# Keep the runner's process tracking variable for job cleanup on cancellation.
env -i HOME="$HOME" PATH="$PATH" OLLAMA_HOST="$OLLAMA_HOST" OLLAMA_NO_CLOUD=1 \
  OLLAMA_MODELS="$OLLAMA_MODELS" RUNNER_TRACKING_ID="${RUNNER_TRACKING_ID:-}" \
  ./bin/ollama serve </dev/null >server.log 2>&1 &
pid=$!
for _ in {1..40}; do
  kill -0 "$pid"
  if curl -fs --max-time 1 "$OLLAMA_URL/api/version" >/dev/null; then break; fi
  sleep 0.25
done
kill -0 "$pid"
curl -fsS --max-time 2 "$OLLAMA_URL/api/tags" >/dev/null
timeout 45 ./bin/ollama pull llama3.2 >pull.log 2>&1 || { tail -c 300 pull.log >&2; exit 1; }
# Ollama may reserialize the registry manifest when it saves the model.
python3 - <<'PY'
import hashlib, json, pathlib
manifest = pathlib.Path("models/manifests/registry.ollama.ai/library/llama3.2/latest")
data = json.loads(manifest.read_bytes())
# This Ollama build appends a link to the original registry manifest.
origin = data["layers"].pop()
if origin.get("digest") != "sha256:a80c4f17acd55265feec403c7aef86be0c25983ab279d83f3bcd3abbcb5b8b72":
    raise SystemExit("Unexpected llama3.2 origin")
canonical = json.dumps(data, sort_keys=True, separators=(",", ":")).encode()
if hashlib.sha256(canonical).hexdigest() != "bd7d51392be3a4ea6132084e68033a3b5d1eb5bfaa120299943da48fb2755ba8":
    raise SystemExit("Unexpected llama3.2 manifest")
PY
curl -fsS --max-time 20 "$OLLAMA_URL/api/chat" \
  -d '{"model":"llama3.2","messages":[{"role":"user","content":"Say hello."}],"stream":false,"options":{"num_predict":12}}' |
  python3 -c 'import json,sys
reply=json.load(sys.stdin)
if not reply.get("done") or not reply["message"]["content"].strip():
    sys.exit("Ollama returned no completed reply")
print("Local Ollama inference passed:",reply["model"])'
if [[ "$mode" == start ]]; then
  printf 'pid=%s\nwork=%s\n' "$pid" "$work" >>"${GITHUB_OUTPUT:?}"
  trap - EXIT
fi
