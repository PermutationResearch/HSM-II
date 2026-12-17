#!/usr/bin/env bash
# Public hook regression: inline fallback model names are refused outside
# src/model_config.rs; tests, constants, and marked pins pass.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
HOOK="${HSM_MODEL_LITERAL_HOOK_UNDER_TEST:-$ROOT/scripts/hooks/model-fallback-literals.py}"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/hsm-model-literals.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$WORK/src/company_os" "$WORK/src/tests"

cat > "$WORK/src/company_os/pinned.rs" <<'RS'
fn model() -> String {
    std::env::var("DEFAULT_LLM_MODEL")
        .unwrap_or_else(|_| "gpt-4o-mini".to_string())
}
fn local() -> String {
    crate::model_config::resolve_model_from_env(
        "qwen3.5:4b",
    )
}
RS
cat > "$WORK/src/company_os/clean.rs" <<'RS'
fn model() -> String {
    std::env::var("DEFAULT_LLM_MODEL")
        .unwrap_or_else(|_| crate::model_config::defaults::REMOTE_CHAT.to_string())
}
fn port() -> String {
    std::env::var("OLLAMA_HOST").unwrap_or_else(|_| "http://localhost".to_string())
}
fn demo() -> String {
    std::env::var("X").unwrap_or_else(|_| "llama3.2".into()) // model-literal: allow demo
}
#[cfg(test)]
mod tests {
    fn fixture() -> String {
        std::env::var("X").unwrap_or_else(|_| "claude-opus-5".into())
    }
}
RS
mkdir -p "$WORK/src"
cat > "$WORK/src/model_config.rs" <<'RS'
pub const REMOTE_CHAT: &str = "gpt-4o-mini";
fn x() -> String { std::env::var("A").unwrap_or_else(|_| "gpt-4o-mini".into()) }
RS
cp "$WORK/src/company_os/pinned.rs" "$WORK/src/tests/pinned_fixture.rs"

cd "$WORK"
if python3 "$HOOK" src/company_os/pinned.rs 2> "$WORK/out"; then
  echo "FAIL: inline fallbacks were accepted" >&2; exit 1
fi
grep -q 'pinned.rs:3: inline fallback model "gpt-4o-mini"' "$WORK/out" \
  || { echo "FAIL: same-line fallback not reported" >&2; cat "$WORK/out" >&2; exit 1; }
grep -q 'pinned.rs:7: inline fallback model "qwen3.5:4b"' "$WORK/out" \
  || { echo "FAIL: wrapped fallback argument not reported" >&2; cat "$WORK/out" >&2; exit 1; }
python3 "$HOOK" src/company_os/clean.rs src/model_config.rs src/tests/pinned_fixture.rs \
  || { echo "FAIL: constants, allowed pins, tests, or model_config were refused" >&2; exit 1; }
echo "model-fallback-literals: ok"
