import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { spawnSync } from "node:child_process";
import { test } from "node:test";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const read = (path) => readFileSync(join(root, path), "utf8");

test("canonical Rust client exposes vLLM as an OpenAI-compatible provider", () => {
  const source = read("src/llm/client.rs");
  assert.match(source, /fn try_vllm\(\) -> Option<\(Self, String, String\)>/);
  assert.match(source, /"vllm" => \{/);
  assert.match(source, /label: "vllm",\s+transport,/);
  assert.match(source, /HSM_VLLM_BASE_URL/);
});

test("one-command startup selects vLLM without falling through to OpenRouter", () => {
  const source = read("scripts/company-os-up.sh");
  assert.match(source, /HSM_AGENT_CHAT_PROVIDER\}" == "vllm"/);
  const branch = source
    .split('elif [[ "${HSM_AGENT_CHAT_PROVIDER}" == "vllm" ]]; then')[1]
    ?.split("unset _vllm_model")[0];
  assert.match(branch, /^\s*export HSM_LLM_PROVIDER_ORDER=vllm$/m);
  assert.doesNotMatch(branch, /HSM_LLM_PROVIDER_ORDER=.*(?:openrouter|\$)/);
  assert.match(source, /HSM_AGENT_CHAT_PROVIDER=vllm but no endpoint answered/);
  assert.match(source, /a vLLM prefill-only worker is not a Company OS generation endpoint/);
});

test("runtime health and operator surfaces advertise the same provider", () => {
  const health = read("src/company_os/agent_runtime.rs");
  const console = read("src/company_os/runtime_console.rs");
  const web = read("web/company-console/app/lib/agent-chat-runtime.ts");
  assert.match(health, /"vllm"/);
  assert.match(health, /HSM_VLLM_BASE_URL/);
  assert.match(console, /"vllm", "vLLM", "Cache-aware local inference lane"/);
  assert.match(web, /provider === "vllm"/);
});

test("operator docs keep dry-run and live readiness claims distinct", () => {
  const guide = read("docs/company-os/VLLM_CACHE_AND_DISAGGREGATED_SERVING.md");
  assert.match(guide, /dry-run.*not GPU or connector readiness/i);
  assert.match(guide, /external request router/i);
  assert.match(guide, /KV production, transfer, and consumption/i);
});

test("launcher dry-run checks LMCache files and ignores stale paths when disabled", () => {
  const run = (extra) =>
    spawnSync("bash", ["scripts/vllm-up.sh", "--dry-run"], {
      cwd: root,
      encoding: "utf8",
      env: {
        ...process.env,
        HSM_VLLM_ENV_FILE: "/dev/null",
        HSM_VLLM_MODEL: "org/model",
        ...extra,
      },
    });
  const missing = run({
    HSM_VLLM_LMCACHE: "TRUE",
    HSM_LMCACHE_CONFIG_FILE: "/path/that/does/not/exist.yaml",
  });
  assert.equal(missing.status, 2);
  assert.match(missing.stderr, /does not exist/);

  const disabled = run({
    HSM_VLLM_LMCACHE: "0",
    HSM_LMCACHE_CONFIG_FILE: "/path/that/does/not/exist.yaml",
  });
  assert.equal(disabled.status, 0, disabled.stderr);
  const manifest = JSON.parse(disabled.stdout);
  assert.equal(manifest.capabilities.lmcache, false);
  assert.deepEqual(manifest.process_env, {});
});

test("Docker dry-run binds the container server to all interfaces", () => {
  const result = spawnSync("bash", ["scripts/vllm-up.sh", "--dry-run"], {
    cwd: root,
    encoding: "utf8",
    env: {
      ...process.env,
      HSM_VLLM_ENV_FILE: "/dev/null",
      HSM_VLLM_MODEL: "org/model",
      HSM_VLLM_USE_DOCKER: "1",
    },
  });
  assert.equal(result.status, 0, result.stderr);
  const manifest = JSON.parse(result.stdout);
  assert.equal(manifest.endpoint.host, "0.0.0.0");
});
