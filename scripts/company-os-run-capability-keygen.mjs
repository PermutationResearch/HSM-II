#!/usr/bin/env node

import { generateKeyPairSync } from "node:crypto";
import { chmodSync, existsSync, lstatSync, renameSync, statSync, writeFileSync } from "node:fs";

const [privatePath, publicPath] = process.argv.slice(2);
if (!privatePath || !publicPath) {
  throw new Error("usage: company-os-run-capability-keygen.mjs <private> <public>");
}

for (const path of [privatePath, publicPath]) {
  if (existsSync(path) && lstatSync(path).isSymbolicLink()) {
    throw new Error(`refusing run-capability key symlink: ${path}`);
  }
}

if (existsSync(privatePath) !== existsSync(publicPath)) {
  throw new Error("run-capability private/public key files must be created and rotated together");
}

function ensurePrivateMode(path) {
  // Reapplying chmod to a file that is already private is unnecessary and can
  // fail under macOS privacy/sandbox policies even for its owning user.
  if ((statSync(path).mode & 0o777) !== 0o600) {
    chmodSync(path, 0o600);
  }
  if ((statSync(path).mode & 0o777) !== 0o600) {
    throw new Error(`run-capability key must have mode 600: ${path}`);
  }
}

if (existsSync(privatePath)) {
  ensurePrivateMode(privatePath);
  ensurePrivateMode(publicPath);
  process.exit(0);
}

const { privateKey, publicKey } = generateKeyPairSync("ed25519");
const privateJwk = privateKey.export({ format: "jwk" });
const publicJwk = publicKey.export({ format: "jwk" });
const privateValue = `base64:${Buffer.from(privateJwk.d, "base64url").toString("base64")}\n`;
const publicValue = `base64:${Buffer.from(publicJwk.x, "base64url").toString("base64")}\n`;
const suffix = `.tmp.${process.pid}`;
const privateTemp = `${privatePath}${suffix}`;
const publicTemp = `${publicPath}${suffix}`;

writeFileSync(privateTemp, privateValue, { encoding: "utf8", mode: 0o600, flag: "wx" });
writeFileSync(publicTemp, publicValue, { encoding: "utf8", mode: 0o600, flag: "wx" });
renameSync(privateTemp, privatePath);
renameSync(publicTemp, publicPath);
ensurePrivateMode(privatePath);
ensurePrivateMode(publicPath);
