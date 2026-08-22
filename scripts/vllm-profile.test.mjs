import assert from "node:assert/strict";
import { test } from "node:test";

import { compileVllmProfile } from "./vllm-profile.mjs";

const base = { HSM_VLLM_MODEL: "org/model" };

test("standalone defaults enable prefix caching and chunked prefill", () => {
  const profile = compileVllmProfile(base);
  assert.equal(profile.role, "standalone");
  assert.equal(profile.capabilities.prefix_caching, true);
  assert.equal(profile.capabilities.chunked_prefill, true);
  assert.ok(profile._launch.args.includes("--enable-prefix-caching"));
  assert.ok(profile._launch.args.includes("--enable-chunked-prefill"));
  assert.equal(profile.capabilities.disaggregated_prefill_decode, false);
});

test("LMCache standalone creates a kv_both connector and exports its config path", () => {
  const profile = compileVllmProfile({
    ...base,
    HSM_VLLM_LMCACHE: "1",
    HSM_LMCACHE_CONFIG_FILE: "/etc/lmcache.yaml",
  });
  assert.deepEqual(profile.kv_transfer_config, {
    kv_connector: "LMCacheConnectorV1",
    kv_role: "kv_both",
  });
  assert.equal(profile._launch.processEnv.LMCACHE_CONFIG_FILE, "/etc/lmcache.yaml");
});

test("prefill and decode roles compile complementary LMCache transfer roles", () => {
  const common = {
    ...base,
    HSM_VLLM_LMCACHE: "true",
    HSM_LMCACHE_CONFIG_FILE: "/etc/lmcache.yaml",
  };
  const prefill = compileVllmProfile({ ...common, HSM_VLLM_ROLE: "prefill" });
  const decode = compileVllmProfile({ ...common, HSM_VLLM_ROLE: "decode" });
  assert.equal(prefill.kv_transfer_config.kv_role, "kv_producer");
  assert.equal(decode.kv_transfer_config.kv_role, "kv_consumer");
  assert.equal(prefill.capabilities.disaggregated_prefill_decode, true);
  assert.equal(decode.capabilities.disaggregated_prefill_decode, true);
});

test("disaggregated roles fail closed without a KV connector", () => {
  assert.throws(
    () => compileVllmProfile({ ...base, HSM_VLLM_ROLE: "decode" }),
    /decode role requires/,
  );
});

test("custom connector role must agree with serving role", () => {
  assert.throws(
    () => compileVllmProfile({
      ...base,
      HSM_VLLM_ROLE: "prefill",
      HSM_VLLM_KV_TRANSFER_CONFIG_JSON: JSON.stringify({
        kv_connector: "NixlConnector",
        kv_role: "kv_consumer",
      }),
    }),
    /kv_producer/,
  );
});

test("speculative decoding uses the version-current JSON configuration by default", () => {
  const profile = compileVllmProfile({
    ...base,
    HSM_VLLM_SPECULATIVE_MODEL: "org/draft",
    HSM_VLLM_SPECULATIVE_TOKENS: "4",
  });
  assert.deepEqual(profile.speculative_config, { model: "org/draft", num_speculative_tokens: 4 });
  assert.ok(profile._launch.args.includes("--speculative-config"));
  assert.equal(profile.capabilities.speculative_decoding, true);
});

test("legacy speculative flags remain explicit and opt-in", () => {
  const profile = compileVllmProfile({
    ...base,
    HSM_VLLM_SPECULATIVE_MODEL: "org/draft",
    HSM_VLLM_SPECULATIVE_CLI: "legacy",
  });
  assert.ok(profile._launch.args.includes("--speculative-model"));
  assert.ok(profile._launch.args.includes("--num-speculative-tokens"));
  assert.ok(!profile._launch.args.includes("--speculative-config"));
});

test("prefill-only roles reject speculative decoding", () => {
  assert.throws(
    () => compileVllmProfile({
      ...base,
      HSM_VLLM_ROLE: "prefill",
      HSM_VLLM_LMCACHE: "1",
      HSM_LMCACHE_CONFIG_FILE: "/etc/lmcache.yaml",
      HSM_VLLM_SPECULATIVE_MODEL: "org/draft",
    }),
    /prefill-only/,
  );
});

test("extra args cannot override managed cache and transfer flags", () => {
  assert.throws(
    () => compileVllmProfile({
      ...base,
      HSM_VLLM_EXTRA_ARGS_JSON: JSON.stringify(["--enable-chunked-prefill"]),
    }),
    /must not override managed flag/,
  );
  assert.throws(
    () => compileVllmProfile({
      ...base,
      HSM_VLLM_EXTRA_ARGS_JSON: JSON.stringify(["--no-enable-chunked-prefill"]),
    }),
    /must not override managed flag/,
  );
});

test("public command redacts the API key and fingerprints are stable", () => {
  const env = { ...base, HSM_VLLM_API_KEY: "secret" };
  const one = compileVllmProfile(env);
  const two = compileVllmProfile(env);
  assert.ok(one.command.args.includes("<redacted>"));
  assert.ok(!JSON.stringify(one.command).includes("secret"));
  assert.equal(one.fingerprint_sha256, two.fingerprint_sha256);
});
