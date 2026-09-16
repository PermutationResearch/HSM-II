import { createPublicKey, verify } from "node:crypto";

// Both signers cover every claim, artifact digest, provenance field, and signer
// identity. Sorting object keys makes the wire format independent of key order.
export function attestationPayload(evidence) {
  function ordered(value) {
    if (Array.isArray(value)) return value.map(ordered);
    if (value && typeof value === "object") {
      return Object.fromEntries(Object.keys(value).sort().map((key) => [key, ordered(value[key])]));
    }
    return value;
  }
  const payload = { ...evidence };
  payload.attestations = evidence.attestations?.map(({ signature, ...identity }) => identity);
  return Buffer.from(JSON.stringify(ordered(payload)), "utf8");
}

export function verifyAttestations(evidence, trustedSigners) {
  const errors = [];
  const provenance = evidence.provenance;
  if (provenance && (Array.isArray(provenance) || Object.keys(provenance).some((key) => !["source_revision", "run_uri", "command", "environment"].includes(key)))) {
    errors.push("attestation provenance contains unknown fields or has an invalid shape");
  }
  for (const field of ["source_revision", "run_uri", "command", "environment"]) {
    if (typeof provenance?.[field] !== "string" || !provenance[field].trim()) {
      errors.push(`attestation provenance.${field} is required`);
    }
  }
  const attestations = evidence.attestations;
  if (!Array.isArray(attestations) || attestations.length !== 2) {
    return [...errors, "attestation requires exactly one producer and one independent verifier signature"];
  }
  const identities = [];
  const keys = [];
  for (const role of ["producer", "verifier"]) {
    const matches = attestations.filter((item) => item?.role === role);
    if (matches.length !== 1) {
      errors.push(`attestation requires exactly one ${role}`);
      continue;
    }
    const item = matches[0];
    if (Object.keys(item).some((key) => !["role", "key_id", "signature"].includes(key))) errors.push(`attestation ${role} contains unknown fields`);
    const matchingSigners = trustedSigners.filter((entry) => entry?.key_id === item.key_id && entry.role === role);
    const signer = matchingSigners.length === 1 ? matchingSigners[0] : null;
    if (!signer || signer.revoked === true || !signer.principal || !signer.gate_ids?.includes(evidence.gate_id)) {
      errors.push(`attestation ${role} key is untrusted, revoked, or outside its gate scope`);
      continue;
    }
    identities.push(signer.principal);
    try {
      const key = createPublicKey(signer.public_key);
      keys.push(key.export({ type: "spki", format: "der" }).toString("base64"));
      if (key.asymmetricKeyType !== "ed25519" || typeof item.signature !== "string"
        || !/^[A-Za-z0-9+/]{86}==$/.test(item.signature)
        || !verify(null, attestationPayload(evidence), key, Buffer.from(item.signature, "base64"))) {
        errors.push(`attestation ${role} signature is invalid`);
      }
    } catch {
      errors.push(`attestation ${role} signature or public key is invalid`);
    }
  }
  if (identities.length === 2 && new Set(identities).size !== 2) errors.push("attestation producer and verifier must be independent principals");
  if (keys.length === 2 && new Set(keys).size !== 2) errors.push("attestation producer and verifier must use independent keys");
  return errors;
}
