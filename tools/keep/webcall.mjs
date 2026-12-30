// What a browser says to `keep serve`, written with Node's own cipher.
import { createCipheriv, createDecipheriv, randomBytes } from "node:crypto";

export function sealed(key, op, name = "", data = "", at = Date.now()) {
  const iv = randomBytes(12);
  const cipher = createCipheriv("aes-256-gcm", key, iv).setAAD(Buffer.from("keep-ask"));
  const body = Buffer.concat([
    cipher.update(JSON.stringify({ op, name, data, at })),
    cipher.final(),
  ]);
  return Buffer.concat([iv, body, cipher.getAuthTag()]).toString("base64");
}

export async function webCall(origin, key, op, name, data) {
  const body = sealed(key, op, name, data);
  const r = await fetch(`${origin}/call`, { method: "POST", body });
  if (!r.ok) throw new Error(`refused: ${r.status}`);
  return readAnswer(key, body, await r.text());
}

export function readAnswer(key, body, answer) {
  const got = Buffer.from(answer, "base64");
  const iv = Buffer.from(body, "base64").subarray(0, 12).toString("base64");
  const cipher = createDecipheriv("aes-256-gcm", key, got.subarray(0, 12))
    .setAAD(Buffer.from(`keep-answer ${iv}`))
    .setAuthTag(got.subarray(-16));
  return JSON.parse(Buffer.concat([cipher.update(got.subarray(12, -16)), cipher.final()]));
}
