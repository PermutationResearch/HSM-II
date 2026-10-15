#!/usr/bin/env node

import { createPrivateKey, createPublicKey, generateKeyPairSync, timingSafeEqual } from "node:crypto";
import { chmodSync, existsSync, lstatSync, readFileSync, renameSync, statSync, writeFileSync } from "node:fs";

const [privatePath, publicPath, option, ...extra] = process.argv.slice(2);
const checkOnly = option === "--check-only";
if (!privatePath || !publicPath || extra.length || (option !== undefined && !checkOnly)) {
  throw new Error("usage: company-os-run-capability-keygen.mjs <private> <public> [--check-only]");
}

for (const path of [privatePath, publicPath]) {
  let metadata;
  try { metadata = lstatSync(path); }
  catch (error) { if (error.code !== "ENOENT") throw error; }
  if (metadata?.isSymbolicLink()) throw new Error(`refusing run-capability key symlink: ${path}`);
  if (metadata && !metadata.isFile()) throw new Error(`refusing non-regular run-capability key file: ${path}`);
}

if (existsSync(privatePath) !== existsSync(publicPath)) {
  throw new Error("run-capability private/public key files must be created and rotated together");
}

function ensurePrivateMode(path) {
  // Reapplying chmod to a file that is already private is unnecessary and can
  // fail under macOS privacy/sandbox policies even for its owning user.
  if ((statSync(path).mode & 0o777) !== 0o600) {
    if (checkOnly) throw new Error(`run-capability key must have mode 600: ${path}`);
    chmodSync(path, 0o600);
  }
  if ((statSync(path).mode & 0o777) !== 0o600) {
    throw new Error(`run-capability key must have mode 600: ${path}`);
  }
}

function decodeMaterial(value) {
  const encoded = value.trim().replace(/^base64:/, "");
  const bytes = Buffer.from(encoded, "base64");
  if (!value.trim().startsWith("base64:") || bytes.length !== 32 || bytes.toString("base64") !== encoded) {
    throw new Error("invalid run-capability key material; expected a base64-encoded 32-byte key");
  }
  return bytes;
}

function validatePair(privateValue, publicValue) {
  const seed = decodeMaterial(privateValue);
  const verificationKey = decodeMaterial(publicValue);
  const privateKey = createPrivateKey({
    key: Buffer.concat([Buffer.from("302e020100300506032b657004220420", "hex"), seed]),
    format: "der", type: "pkcs8",
  });
  const derived = createPublicKey(privateKey).export({ format: "jwk" });
  if (!timingSafeEqual(Buffer.from(derived.x, "base64url"), verificationKey)) {
    throw new Error("run-capability signing authority does not match the verification key; reconcile the configured pair without automatic rotation");
  }
}

function validateAuthority(privateValue, publicValue) {
  validatePair(privateValue, publicValue);
  validatePair(
    process.env.HSM_RUN_CAPABILITY_SIGNING_KEY ?? privateValue,
    process.env.HSM_RUN_CAPABILITY_VERIFYING_KEY ?? publicValue,
  );
}

if (existsSync(privatePath)) {
  validateAuthority(readFileSync(privatePath, "utf8"), readFileSync(publicPath, "utf8"));
  ensurePrivateMode(privatePath);
  ensurePrivateMode(publicPath);
  process.exit(0);
}

if (checkOnly) throw new Error("run-capability authority is not configured; read-only checks do not create keys");

const { privateKey, publicKey } = generateKeyPairSync("ed25519");
const privateJwk = privateKey.export({ format: "jwk" });
const publicJwk = publicKey.export({ format: "jwk" });
const privateValue = `base64:${Buffer.from(privateJwk.d, "base64url").toString("base64")}\n`;
const publicValue = `base64:${Buffer.from(publicJwk.x, "base64url").toString("base64")}\n`;
validateAuthority(privateValue, publicValue);
const suffix = `.tmp.${process.pid}`;
const privateTemp = `${privatePath}${suffix}`;
const publicTemp = `${publicPath}${suffix}`;

writeFileSync(privateTemp, privateValue, { encoding: "utf8", mode: 0o600, flag: "wx" });
writeFileSync(publicTemp, publicValue, { encoding: "utf8", mode: 0o600, flag: "wx" });
renameSync(privateTemp, privatePath);
renameSync(publicTemp, publicPath);
ensurePrivateMode(privatePath);
ensurePrivateMode(publicPath);
