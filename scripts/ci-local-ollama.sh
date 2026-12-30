#!/usr/bin/env bash
# Local CPU backend for the Ollama lane on an otherwise empty Linux runner.
# The configured external server path never invokes this script.
set -euo pipefail
mode=${1:-}
case "$mode" in
  probe|start) model=hsm-smoke:0.5b; limit=16 ;;
  context) model=hsm-context:0.5b; limit=64 ;;
  *) echo "expected probe, start or context" >&2; exit 2 ;;
esac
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
timeout 45 ./bin/ollama pull qwen2.5:0.5b >pull.log 2>&1 || { tail -c 300 pull.log >&2; exit 1; }
# Ollama may reserialize the registry manifest when it saves the model.
python3 - <<'PY'
import hashlib, json, pathlib
manifest = pathlib.Path("models/manifests/registry.ollama.ai/library/qwen2.5/0.5b")
data = json.loads(manifest.read_bytes())
# This Ollama build appends a link to the original registry manifest.
origin = data["layers"].pop()
if origin.get("digest") != "sha256:a8b0c51577010a279d933d14c2a8ab4b268079d44c5c8830c0a93900f1827c67":
    raise SystemExit("Unexpected qwen2.5 origin")
canonical = json.dumps(data, sort_keys=True, separators=(",", ":")).encode()
if hashlib.sha256(canonical).hexdigest() != "01262239c827b3016002318ded94f1d422269107db283769b9078f3b487894b5":
    raise SystemExit("Unexpected qwen2.5 manifest")
PY
# The 38-turn smoke only needs dispatch evidence. Give the 22 scored
# context turns more room, with the same sampling seed on both sides.
printf 'FROM qwen2.5:0.5b\nPARAMETER num_predict %s\n' "$limit" >Modelfile
if [[ "$mode" == context ]]; then
  printf 'PARAMETER seed 42\n' >>Modelfile
fi
timeout 10 ./bin/ollama create "$model" -f Modelfile >create.log 2>&1 || { tail -c 300 create.log >&2; exit 1; }
curl -fsS --max-time 20 "$OLLAMA_URL/api/chat" \
  -d '{"model":"'"$model"'","messages":[{"role":"user","content":"Say hello."}],"stream":false}' |
  python3 -c 'import json,sys
reply=json.load(sys.stdin)
if reply.get("model") != sys.argv[1] or not 0 < reply.get("eval_count", 0) <= int(sys.argv[2]):
    sys.exit("Unexpected Ollama model or output length")
if not reply.get("done") or not reply["message"]["content"].strip():
    sys.exit("Ollama returned no completed reply")
print("Local Ollama inference passed:",reply["model"])' "$model" "$limit"
if [[ "$mode" != probe ]]; then
  echo "OLLAMA_MODEL=$model" >>"${GITHUB_ENV:?}"
  printf 'pid=%s\nwork=%s\n' "$pid" "$work" >>"${GITHUB_OUTPUT:?}"
  trap - EXIT
fi
