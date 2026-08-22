#!/usr/bin/env node

import { createHash } from "node:crypto";
import { pathToFileURL } from "node:url";

const TRUE_VALUES = new Set(["1", "true", "yes", "on"]);
const FALSE_VALUES = new Set(["0", "false", "no", "off"]);
const ROLES = new Set(["standalone", "prefill", "decode"]);
const SPECULATIVE_CLIS = new Set(["json", "legacy"]);
const RESERVED_EXTRA_FLAGS = [
  "--api-key",
  "--disable-chunked-prefill",
  "--disable-prefix-caching",
  "--enable-chunked-prefill",
  "--enable-prefix-caching",
  "--host",
  "--kv-transfer-config",
  "--max-num-batched-tokens",
  "--model",
  "--no-enable-chunked-prefill",
  "--no-enable-prefix-caching",
  "--num-speculative-tokens",
  "--port",
  "--speculative-config",
  "--speculative-model",
];

function fail(message) {
  throw new Error(message);
}

function nonEmpty(value, name, fallback = undefined) {
  const selected = value === undefined || value === "" ? fallback : value;
  if (selected === undefined || String(selected).trim() === "") {
    fail(`${name} must be non-empty`);
  }
  const normalized = String(selected).trim();
  if (normalized.includes("\n") || normalized.includes("\r")) {
    fail(`${name} must not contain newlines`);
  }
  return normalized;
}

function booleanValue(value, name, fallback) {
  if (value === undefined || value === "") return fallback;
  const normalized = String(value).trim().toLowerCase();
  if (TRUE_VALUES.has(normalized)) return true;
  if (FALSE_VALUES.has(normalized)) return false;
  fail(`${name} must be one of 1|0|true|false|yes|no|on|off`);
}

function positiveInteger(value, name, fallback = undefined) {
  if ((value === undefined || value === "") && fallback !== undefined) return fallback;
  if (value === undefined || value === "") return undefined;
  const number = Number(value);
  if (!Number.isSafeInteger(number) || number <= 0) {
    fail(`${name} must be a positive integer`);
  }
  return number;
}

function jsonValue(value, name, expected) {
  if (value === undefined || value === "") return undefined;
  let parsed;
  try {
    parsed = JSON.parse(value);
  } catch (error) {
    fail(`${name} must be valid JSON: ${error.message}`);
  }
  if (expected === "object" && (parsed === null || Array.isArray(parsed) || typeof parsed !== "object")) {
    fail(`${name} must be a JSON object`);
  }
  if (expected === "array" && !Array.isArray(parsed)) {
    fail(`${name} must be a JSON array`);
  }
  return parsed;
}

function compactJson(value) {
  return JSON.stringify(value);
}

function validateKvTransferConfig(config, role, lmcacheEnabled) {
  const connector = nonEmpty(config.kv_connector, "kv_transfer_config.kv_connector");
  const kvRole = nonEmpty(config.kv_role, "kv_transfer_config.kv_role");
  const expectedRole = role === "prefill" ? "kv_producer" : role === "decode" ? "kv_consumer" : "kv_both";
  if (kvRole !== expectedRole) {
    fail(`kv_transfer_config.kv_role must be ${expectedRole} for role ${role}`);
  }
  if (lmcacheEnabled && !connector.toLowerCase().includes("lmcache")) {
    fail("HSM_VLLM_LMCACHE=1 requires an LMCache kv_connector");
  }
}

function validateExtraArgs(extraArgs) {
  for (const [index, value] of extraArgs.entries()) {
    if (typeof value !== "string" || value.trim() === "" || value.includes("\n") || value.includes("\r")) {
      fail(`HSM_VLLM_EXTRA_ARGS_JSON[${index}] must be a non-empty single-line string`);
    }
    const reserved = RESERVED_EXTRA_FLAGS.find((flag) => value === flag || value.startsWith(`${flag}=`));
    if (reserved) {
      fail(`HSM_VLLM_EXTRA_ARGS_JSON must not override managed flag ${reserved}`);
    }
  }
}

export function compileVllmProfile(env = process.env) {
  const role = nonEmpty(env.HSM_VLLM_ROLE, "HSM_VLLM_ROLE", "standalone").toLowerCase();
  if (!ROLES.has(role)) fail("HSM_VLLM_ROLE must be standalone|prefill|decode");

  const model = nonEmpty(env.HSM_VLLM_MODEL ?? env.HSM_AGENT_CHAT_MODEL, "HSM_VLLM_MODEL");
  const host = nonEmpty(env.HSM_VLLM_HOST, "HSM_VLLM_HOST", "127.0.0.1");
  const port = positiveInteger(env.HSM_VLLM_PORT, "HSM_VLLM_PORT", 8000);
  if (port > 65535) fail("HSM_VLLM_PORT must be <= 65535");

  const prefixCaching = booleanValue(env.HSM_VLLM_PREFIX_CACHING, "HSM_VLLM_PREFIX_CACHING", true);
  const chunkedPrefill = booleanValue(env.HSM_VLLM_CHUNKED_PREFILL, "HSM_VLLM_CHUNKED_PREFILL", true);
  const lmcacheEnabled = booleanValue(env.HSM_VLLM_LMCACHE, "HSM_VLLM_LMCACHE", false);
  const lmcacheConfigFile = env.HSM_LMCACHE_CONFIG_FILE
    ? nonEmpty(env.HSM_LMCACHE_CONFIG_FILE, "HSM_LMCACHE_CONFIG_FILE")
    : undefined;
  if (lmcacheEnabled && !lmcacheConfigFile) {
    fail("HSM_VLLM_LMCACHE=1 requires HSM_LMCACHE_CONFIG_FILE");
  }

  let kvTransferConfig = jsonValue(
    env.HSM_VLLM_KV_TRANSFER_CONFIG_JSON,
    "HSM_VLLM_KV_TRANSFER_CONFIG_JSON",
    "object",
  );
  if (!kvTransferConfig && lmcacheEnabled) {
    kvTransferConfig = {
      kv_connector: "LMCacheConnectorV1",
      kv_role: role === "prefill" ? "kv_producer" : role === "decode" ? "kv_consumer" : "kv_both",
    };
  }
  if (role !== "standalone" && !kvTransferConfig) {
    fail(`${role} role requires HSM_VLLM_LMCACHE=1 or HSM_VLLM_KV_TRANSFER_CONFIG_JSON`);
  }
  if (kvTransferConfig) validateKvTransferConfig(kvTransferConfig, role, lmcacheEnabled);

  const speculativeModel = env.HSM_VLLM_SPECULATIVE_MODEL
    ? nonEmpty(env.HSM_VLLM_SPECULATIVE_MODEL, "HSM_VLLM_SPECULATIVE_MODEL")
    : undefined;
  const suppliedSpeculativeConfig = jsonValue(
    env.HSM_VLLM_SPECULATIVE_CONFIG_JSON,
    "HSM_VLLM_SPECULATIVE_CONFIG_JSON",
    "object",
  );
  if (speculativeModel && suppliedSpeculativeConfig) {
    fail("set only one of HSM_VLLM_SPECULATIVE_MODEL or HSM_VLLM_SPECULATIVE_CONFIG_JSON");
  }
  const speculativeEnabled = Boolean(speculativeModel || suppliedSpeculativeConfig);
  if (role === "prefill" && speculativeEnabled) {
    fail("speculative decoding is invalid on a prefill-only role");
  }
  const speculativeCli = nonEmpty(
    env.HSM_VLLM_SPECULATIVE_CLI,
    "HSM_VLLM_SPECULATIVE_CLI",
    "json",
  ).toLowerCase();
  if (!SPECULATIVE_CLIS.has(speculativeCli)) {
    fail("HSM_VLLM_SPECULATIVE_CLI must be json|legacy");
  }
  if (suppliedSpeculativeConfig && speculativeCli === "legacy") {
    fail("HSM_VLLM_SPECULATIVE_CONFIG_JSON requires HSM_VLLM_SPECULATIVE_CLI=json");
  }
  const speculativeTokens = speculativeEnabled
    ? positiveInteger(env.HSM_VLLM_SPECULATIVE_TOKENS, "HSM_VLLM_SPECULATIVE_TOKENS", 5)
    : undefined;
  const speculativeConfig = suppliedSpeculativeConfig ?? (speculativeModel
    ? { model: speculativeModel, num_speculative_tokens: speculativeTokens }
    : undefined);

  const maxNumBatchedTokens = positiveInteger(
    env.HSM_VLLM_MAX_NUM_BATCHED_TOKENS,
    "HSM_VLLM_MAX_NUM_BATCHED_TOKENS",
  );
  const extraArgs = jsonValue(env.HSM_VLLM_EXTRA_ARGS_JSON, "HSM_VLLM_EXTRA_ARGS_JSON", "array") ?? [];
  validateExtraArgs(extraArgs);

  const args = ["serve", model, "--host", host, "--port", String(port)];
  if (prefixCaching) args.push("--enable-prefix-caching");
  if (chunkedPrefill) args.push("--enable-chunked-prefill");
  if (maxNumBatchedTokens) args.push("--max-num-batched-tokens", String(maxNumBatchedTokens));
  if (kvTransferConfig) args.push("--kv-transfer-config", compactJson(kvTransferConfig));
  if (speculativeConfig) {
    if (speculativeCli === "json") {
      args.push("--speculative-config", compactJson(speculativeConfig));
    } else {
      args.push("--speculative-model", speculativeModel, "--num-speculative-tokens", String(speculativeTokens));
    }
  }
  if (env.HSM_VLLM_API_KEY) {
    args.push("--api-key", nonEmpty(env.HSM_VLLM_API_KEY, "HSM_VLLM_API_KEY"));
  }
  args.push(...extraArgs);

  const publicArgs = [...args];
  const apiKeyIndex = publicArgs.indexOf("--api-key");
  if (apiKeyIndex >= 0) publicArgs[apiKeyIndex + 1] = "<redacted>";

  const capabilities = {
    prefix_caching: prefixCaching,
    chunked_prefill: chunkedPrefill,
    lmcache: lmcacheEnabled,
    disaggregated_prefill_decode: role !== "standalone",
    speculative_decoding: speculativeEnabled,
  };
  const fingerprintInput = { role, model, host, port, capabilities, kvTransferConfig, speculativeConfig, extraArgs };
  const fingerprint = createHash("sha256").update(compactJson(fingerprintInput)).digest("hex");
  const processEnv = lmcacheEnabled && lmcacheConfigFile
    ? { LMCACHE_CONFIG_FILE: lmcacheConfigFile }
    : {};

  return {
    schema: "hsm.vllm_serving_profile.v1",
    fingerprint_sha256: fingerprint,
    role,
    model,
    endpoint: { host, port, base_url: `http://${host}:${port}/v1` },
    capabilities,
    kv_transfer_config: kvTransferConfig ?? null,
    speculative_config: speculativeConfig ?? null,
    process_env: processEnv,
    command: { executable: "vllm", args: publicArgs },
    _launch: { args, processEnv },
  };
}

function publicManifest(profile) {
  const { _launch, ...manifest } = profile;
  return manifest;
}

function usage() {
  return "usage: node scripts/vllm-profile.mjs <check|manifest|args|env>";
}

function main() {
  const command = process.argv[2] ?? "manifest";
  const profile = compileVllmProfile(process.env);
  if (command === "check") {
    process.stdout.write(`vLLM profile valid: ${profile.fingerprint_sha256}\n`);
  } else if (command === "manifest") {
    process.stdout.write(`${JSON.stringify(publicManifest(profile), null, 2)}\n`);
  } else if (command === "args") {
    process.stdout.write(`${profile._launch.args.join("\n")}\n`);
  } else if (command === "env") {
    for (const [key, value] of Object.entries(profile._launch.processEnv)) {
      process.stdout.write(`${key}=${value}\n`);
    }
  } else {
    fail(usage());
  }
}

const isMain = process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href;
if (isMain) {
  try {
    main();
  } catch (error) {
    process.stderr.write(`vllm-profile: ${error.message}\n`);
    process.exitCode = 2;
  }
}
