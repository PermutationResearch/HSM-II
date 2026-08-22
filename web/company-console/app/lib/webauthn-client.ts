import { isRecordValue, isStringValue, type JsonValue } from "@/app/lib/json-value";

type WebAuthnData =
  | JsonValue
  | ArrayBuffer
  | { [key: string]: WebAuthnData }
  | WebAuthnData[];
export type WebAuthnJson = { [key: string]: WebAuthnData };
type WebAuthnObject = WebAuthnJson;

export type WebAuthnApprovalFacts = {
  actionKind: string;
  riskScore?: number;
  osDecision: string;
  humanOverride: string;
  context: unknown;
  workflowId?: string;
};

type WebAuthnAuthenticationStartPayload = {
  actionKind: string;
  riskScore?: number;
  osDecision: string;
  humanOverride: string;
  context: WebAuthnData;
  workflowId?: string;
};

export type WebAuthnDecisionTarget =
  | {
      kind: "task_decision";
      taskId: string;
      decisionMode: "auto" | "admin_required" | "blocked";
      reason: string;
    }
  | {
      kind: "email_decision";
      itemId: string;
      decision: "approve" | "reject";
      reason: string;
    }
  | {
      kind: "task_state_decision";
      taskId: string;
      state: "done" | "closed";
      sourceChannelId: string;
      sourceMessageId: string;
    }
  | {
      kind: "dsh_capability_promotion";
      adaptationId: string;
      expectedVersion: number;
      reason: string;
    };

function decodeBase64Url(value: string): ArrayBuffer {
  const normalized = value.replace(/-/g, "+").replace(/_/g, "/");
  const padded = normalized.padEnd(Math.ceil(normalized.length / 4) * 4, "=");
  const binary = atob(padded);
  const bytes = new Uint8Array(binary.length);
  for (let index = 0; index < binary.length; index += 1) {
    bytes[index] = binary.charCodeAt(index);
  }
  return bytes.buffer;
}

function encodeBase64Url(value: ArrayBuffer): string {
  const bytes = new Uint8Array(value);
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/g, "");
}

function isWebAuthnObject(value: WebAuthnData | undefined): value is WebAuthnObject {
  return isRecordValue(value);
}

function cloneOptions(value: WebAuthnJson): WebAuthnObject {
  // SAFETY: JSON round-tripping a WebAuthnJson value preserves its string-keyed JSON object contract.
  return JSON.parse(JSON.stringify(value));
}

function decodeDescriptorIds(value: WebAuthnData): WebAuthnData {
  if (!Array.isArray(value)) return value;
  return value.map((descriptor) => {
    if (!isWebAuthnObject(descriptor)) return descriptor;
    // SAFETY: the object guard above excludes primitives and the surrounding array branch excludes the container itself.
    const copy = { ...descriptor };
    if (isStringValue(copy.id)) copy.id = decodeBase64Url(copy.id);
    return copy;
  });
}

function browserOptions<T extends object>(value: WebAuthnObject): T {
  // SAFETY: the caller validates the server contract and converts every encoded credential id before this boundary.
  return value as T;
}

/** Convert serialized CreationChallengeResponse.publicKey into browser options. */
export function creationOptions(json: WebAuthnJson): CredentialCreationOptions {
  const publicKey = cloneOptions(json);
  if (!isStringValue(publicKey.challenge)) throw new Error("WebAuthn creation challenge is missing");
  publicKey.challenge = decodeBase64Url(publicKey.challenge);
  const user = publicKey.user;
  // SAFETY: WebAuthn challenge payloads encode user as a string-keyed object; the id check below validates its required field.
  if (!isWebAuthnObject(user) || !isStringValue(user.id)) {
    throw new Error("WebAuthn creation user id is missing");
  }
  // SAFETY: the preceding guard established both the user object contract and a string id before decoding it.
  publicKey.user = { ...user, id: decodeBase64Url(user.id) };
  publicKey.excludeCredentials = decodeDescriptorIds(publicKey.excludeCredentials);
  // SAFETY: the server-generated creation contract was cloned, and its challenge and user id were converted to ArrayBuffers above.
  return { publicKey: browserOptions<PublicKeyCredentialCreationOptions>(publicKey) };
}

/** Convert serialized RequestChallengeResponse.publicKey into browser options. */
export function requestOptions(json: WebAuthnJson): CredentialRequestOptions {
  const publicKey = cloneOptions(json);
  if (!isStringValue(publicKey.challenge)) throw new Error("WebAuthn request challenge is missing");
  publicKey.challenge = decodeBase64Url(publicKey.challenge);
  publicKey.allowCredentials = decodeDescriptorIds(publicKey.allowCredentials);
  // SAFETY: the server-generated request contract was cloned, and its challenge and credential ids were converted to ArrayBuffers above.
  return { publicKey: browserOptions<PublicKeyCredentialRequestOptions>(publicKey) };
}

/** Build the camelCase request expected by the Rust registration DTO. */
export function registrationFinishBody(ceremonyId: string, response: WebAuthnJson) {
  return { ceremonyId, response } satisfies WebAuthnJson;
}

/** Build the camelCase payload whose exact facts are bound into the challenge. */
export function authenticationStartBody(facts: WebAuthnApprovalFacts) {
  const body: WebAuthnAuthenticationStartPayload = {
    actionKind: facts.actionKind,
    osDecision: facts.osDecision,
    humanOverride: facts.humanOverride,
    context: JSON.parse(JSON.stringify(facts.context)),
  };
  if (facts.riskScore !== undefined) body.riskScore = facts.riskScore;
  if (facts.workflowId) body.workflowId = facts.workflowId;
  return body satisfies WebAuthnJson;
}

/** Ask the server to resolve and bind the current authoritative item snapshot. */
export function decisionAuthenticationStartBody(target: WebAuthnDecisionTarget) {
  return { target } satisfies WebAuthnJson;
}

/** Serialize a browser credential using the exact JSON names expected by webauthn-rs. */
export function serializePublicKeyCredential(credential: PublicKeyCredential) {
  const response = credential.response;
  const serialized = {
    id: credential.id,
    rawId: encodeBase64Url(credential.rawId),
    type: credential.type,
    extensions: JSON.parse(JSON.stringify(credential.getClientExtensionResults?.() ?? {})),
    response: {
      clientDataJSON: encodeBase64Url(response.clientDataJSON),
    },
  } satisfies WebAuthnJson;
  const responseJson: WebAuthnObject = serialized.response;
  if ("attestationObject" in response) {
    // SAFETY: presence of attestationObject distinguishes the registration response in the WebAuthn browser contract.
    responseJson.attestationObject = encodeBase64Url(
      (response as AuthenticatorAttestationResponse).attestationObject,
    );
    // SAFETY: the same attestationObject discriminator establishes the registration response contract.
    const transports = (response as AuthenticatorAttestationResponse).getTransports?.();
    if (transports && transports.length > 0) responseJson.transports = transports;
  } else {
    // SAFETY: WebAuthn responses are registration or assertion responses; absence of attestationObject selects assertion.
    const assertion = response as AuthenticatorAssertionResponse;
    responseJson.authenticatorData = encodeBase64Url(assertion.authenticatorData);
    responseJson.signature = encodeBase64Url(assertion.signature);
    responseJson.userHandle = assertion.userHandle ? encodeBase64Url(assertion.userHandle) : null;
  }
  return serialized;
}

function ensureCredentialApi(): void {
  if (!globalThis.navigator?.credentials) {
    throw new Error("This browser does not provide WebAuthn credentials");
  }
}

export async function createPasskey(options: WebAuthnJson): Promise<WebAuthnJson> {
  ensureCredentialApi();
  const credential = await navigator.credentials.create(creationOptions(options));
  if (!credential || !("response" in credential) || !("rawId" in credential)) {
    throw new Error("WebAuthn registration was cancelled or returned an invalid credential");
  }
  // SAFETY: the preceding response/rawId guards establish the PublicKeyCredential fields used by the serializer.
  return serializePublicKeyCredential(credential as PublicKeyCredential);
}

export async function getPasskey(options: WebAuthnJson): Promise<WebAuthnJson> {
  ensureCredentialApi();
  const credential = await navigator.credentials.get(requestOptions(options));
  if (!credential || !("response" in credential) || !("rawId" in credential)) {
    throw new Error("WebAuthn authentication was cancelled or returned an invalid credential");
  }
  // SAFETY: the preceding response/rawId guards establish the PublicKeyCredential fields used by the serializer.
  return serializePublicKeyCredential(credential as PublicKeyCredential);
}
