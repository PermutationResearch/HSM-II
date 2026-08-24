#!/usr/bin/env node

import { generateKeyPairSync } from "node:crypto";
import { chmodSync, existsSync, lstatSync, renameSync, writeFileSync } from "node:fs";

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
if (existsSync(privatePath)) {
  chmodSync(privatePath, 0o600);
  chmodSync(publicPath, 0o600);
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
chmodSync(privatePath, 0o600);
chmodSync(publicPath, 0o600);
