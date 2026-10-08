const LIFECYCLE_SCHEMA = "hsm.extension.lifecycle.v1";
const NEGOTIATION_SCHEMA = "hsm.extension.negotiation.v1";
const CONTRACT_VERSION = "hsm-extension/1";
export const MAX_LIFECYCLE_FRAME_BYTES = 256 * 1024;

export function encodeFrame(request) {
  validateLifecycleRequest(request);
  const encoded = new TextEncoder().encode(JSON.stringify(request));
  if (encoded.byteLength > MAX_LIFECYCLE_FRAME_BYTES) throw new Error("lifecycle frame exceeds 256 KiB");
  return encoded;
}

export function decodeFrame(frame) {
  if (!(frame instanceof Uint8Array)) throw new Error("lifecycle frame must be bytes");
  if (frame.byteLength > MAX_LIFECYCLE_FRAME_BYTES) throw new Error("lifecycle frame exceeds 256 KiB");
  const request = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(frame));
  validateLifecycleRequest(request);
  return request;
}

const INVOCATION_METHODS = new Set(["invoke", "event", "cancel", "suspend", "resume", "finalize"]);
const LIFECYCLE_METHODS = new Set(["initialize", "negotiate", ...INVOCATION_METHODS, "health", "shutdown"]);
const IDENTIFIER = /^[A-Za-z0-9][A-Za-z0-9._:-]*$/;

function validateLifecycleRequest(request) {
  if (request == null || typeof request !== "object" || Array.isArray(request)) throw new Error("lifecycle request must be an object");
  if (request.schema !== LIFECYCLE_SCHEMA) throw new Error("lifecycle request schema is invalid");
  if (typeof request.requestId !== "string" || request.requestId.length === 0) throw new Error("lifecycle request id is invalid");
  if (!LIFECYCLE_METHODS.has(request.method)) throw new Error("lifecycle request method is invalid");
  if (typeof request.extensionId !== "string" || !IDENTIFIER.test(request.extensionId)) throw new Error("lifecycle extension id is invalid");
  if (typeof request.extensionVersion !== "string" || request.extensionVersion.trim().length === 0) throw new Error("lifecycle extension version is invalid");
  if (INVOCATION_METHODS.has(request.method) && (typeof request.invocationId !== "string" || request.invocationId.length === 0)) throw new Error("lifecycle invocation id is required");
}

function validateLifecycleResponse(response) {
  if (response == null || typeof response !== "object" || Array.isArray(response)) throw new Error("lifecycle response must be an object");
  if (response.schema !== LIFECYCLE_SCHEMA) throw new Error("lifecycle response schema is invalid");
  if (!LIFECYCLE_METHODS.has(response.method)) throw new Error("lifecycle response method is invalid");
  if (typeof response.accepted !== "boolean") throw new Error("lifecycle response accepted flag is invalid");
  if (response.accepted && response.error != null) throw new Error("accepted lifecycle response cannot contain an error");
  if (!response.accepted && response.error == null) throw new Error("rejected lifecycle response requires an error");
  if (INVOCATION_METHODS.has(response.method) && (typeof response.invocationId !== "string" || response.invocationId.length === 0)) throw new Error("lifecycle response invocation id is required");
}

export class Session {
  #features;
  #invocations = new Map();
  #pendingRequests = new Map();

  constructor({ transport, extensionId, extensionVersion, idFactory = () => globalThis.crypto.randomUUID() }) {
    this.transport = transport;
    this.extensionId = extensionId;
    this.extensionVersion = extensionVersion;
    this.idFactory = idFactory;
  }

  negotiate(requestedCapabilities = []) {
    return this.#issue("negotiate", undefined, {
      schema: NEGOTIATION_SCHEMA,
      protocolVersions: [CONTRACT_VERSION],
      transport: this.transport,
      requestedCapabilities,
    }, undefined, undefined);
  }

  invoke(invocationId, payload) {
    if (!this.#features) throw new Error("successful negotiation is required");
    if (this.#invocations.has(invocationId)) throw new Error("invocation id has already been used");
    this.#invocations.set(invocationId, "pending");
    return this.#issue("invoke", invocationId, payload, undefined, "active");
  }

  cancel(invocationId, payload) {
    if (!this.#features) throw new Error("successful negotiation is required");
    if (this.#features.cancellation !== true) throw new Error("cancellation was not negotiated");
    const previous = this.#invocations.get(invocationId);
    if (!["active", "suspended"].includes(previous)) throw new Error("invocation is not active in this session");
    this.#invocations.set(invocationId, "cancel_pending");
    return this.#issue("cancel", invocationId, payload, previous, "cancelled");
  }

  applyResponse(request, response) {
    if (response.requestId !== request.requestId) throw new Error("response request id does not correlate");
    if (response.method !== request.method) throw new Error("response method does not correlate");
    if (response.invocationId !== request.invocationId) throw new Error("response invocation id does not correlate");
    validateLifecycleResponse(response);
    const pending = this.#pendingRequests.get(request.requestId);
    if (!pending) throw new Error("request is not pending in this session");
    if (pending.method !== request.method || pending.invocationId !== request.invocationId) throw new Error("request does not correlate with the pending session operation");
    this.#pendingRequests.delete(request.requestId);
    if (request.method === "negotiate") {
      try {
        this.#applyNegotiationResponse(response);
      } catch (error) {
        this.#features = undefined;
        this.#invocations.clear();
        this.#pendingRequests.clear();
        throw error;
      }
      return;
    }
    // Event acknowledgements do not transition invocation lifecycle state.
    if (pending.invocationId !== undefined && pending.method !== "event") {
      const next = response.accepted ? pending.acceptedState : pending.rejectedState;
      if (next === undefined) this.#invocations.delete(pending.invocationId);
      else this.#invocations.set(pending.invocationId, next);
    }
  }

  #applyNegotiationResponse(response) {
    if (!response.accepted) {
      this.#features = undefined;
      this.#invocations.clear();
      return;
    }
    const negotiation = response.payload;
    if (negotiation == null || typeof negotiation !== "object" || negotiation.schema !== NEGOTIATION_SCHEMA || negotiation.accepted !== true) throw new Error("negotiation response payload is invalid");
    if (negotiation.extensionId !== this.extensionId || negotiation.extensionVersion !== this.extensionVersion || negotiation.protocolVersion !== CONTRACT_VERSION) throw new Error("negotiation response does not match this session");
    if (negotiation.features == null || typeof negotiation.features !== "object") throw new Error("negotiation response features are invalid");
    this.#features = { ...negotiation.features };
    this.#invocations.clear();
    this.#pendingRequests.clear();
  }

  event(invocationId, payload) {
    if (this.#features?.streaming !== true) throw new Error("streaming was not negotiated");
    if (this.#invocations.get(invocationId) !== "active") throw new Error("invocation is not active");
    return this.#issue("event", invocationId, payload, "active", "active");
  }

  suspend(invocationId) {
    this.#requireResumability();
    if (this.#invocations.get(invocationId) !== "active") throw new Error("invocation is not active");
    this.#invocations.set(invocationId, "suspend_pending");
    return this.#issue("suspend", invocationId, null, "active", "suspended");
  }

  resume(invocationId) {
    this.#requireResumability();
    if (this.#invocations.get(invocationId) !== "suspended") throw new Error("invocation is not suspended");
    this.#invocations.set(invocationId, "resume_pending");
    return this.#issue("resume", invocationId, null, "suspended", "active");
  }

  finalize(invocationId, payload) {
    if (!["active", "suspended"].includes(this.#invocations.get(invocationId))) throw new Error("invocation is not finalizable");
    const previous = this.#invocations.get(invocationId);
    this.#invocations.set(invocationId, "finalize_pending");
    return this.#issue("finalize", invocationId, payload, previous, "finalized");
  }

  #requireResumability() {
    if (!this.#features) throw new Error("successful negotiation is required");
    if (this.#features.resumability !== true) throw new Error("resumability was not negotiated");
  }

  #issue(method, invocationId, payload, rejectedState, acceptedState) {
    const request = {
      schema: LIFECYCLE_SCHEMA,
      requestId: this.idFactory(),
      method,
      extensionId: this.extensionId,
      extensionVersion: this.extensionVersion,
      payload,
    };
    if (invocationId !== undefined) request.invocationId = invocationId;
    this.#pendingRequests.set(request.requestId, { method, invocationId, rejectedState, acceptedState });
    return request;
  }
}

export class OutcomeEvidence {
  constructor(fields) {
    const allowed = new Set(["qualityMillis", "costMicrounits", "latencyMillis", "reliabilityMillis", "humanInterventions", "completedTasks"]);
    if (fields == null || typeof fields !== "object" || Object.keys(fields).some((name) => !allowed.has(name))) throw new Error("outcome evidence contains unsupported fields");
    for (const name of allowed) if (!Number.isSafeInteger(fields[name]) || fields[name] < 0) throw new Error(`${name} must be a non-negative safe integer`);
    Object.assign(this, fields);
  }

  compare(candidate, minimumTasks = 10) {
    if (this.completedTasks < minimumTasks || candidate.completedTasks < minimumTasks) return "insufficient_evidence";
    const regression = candidate.qualityMillis < this.qualityMillis
      || candidate.reliabilityMillis < this.reliabilityMillis
      || candidate.costMicrounits > this.costMicrounits
      || candidate.latencyMillis > this.latencyMillis
      || candidate.humanInterventions > this.humanInterventions;
    if (regression) return "reject_regression";
    const gain = candidate.qualityMillis > this.qualityMillis
      || candidate.reliabilityMillis > this.reliabilityMillis
      || candidate.costMicrounits < this.costMicrounits
      || candidate.latencyMillis < this.latencyMillis
      || candidate.humanInterventions < this.humanInterventions;
    return gain ? "promote" : "no_gain";
  }
}

const SHA256 = /^sha256:[a-f0-9]{64}$/;

export class AttemptEvidence {
  constructor(fields) {
    const allowed = new Set(["contextDigest", "trajectoryDigest", "failureDigest", "correctionDigest", "verifierDigest", "spendMicrounits"]);
    if (fields == null || typeof fields !== "object" || Object.keys(fields).some((name) => !allowed.has(name))) throw new Error("attempt evidence contains unsupported fields");
    for (const name of ["contextDigest", "trajectoryDigest", "verifierDigest"]) {
      if (!SHA256.test(fields[name] ?? "")) throw new Error(`${name} must be a SHA-256 digest`);
    }
    for (const name of ["failureDigest", "correctionDigest"]) {
      if (fields[name] != null && !SHA256.test(fields[name])) throw new Error(`${name} must be a SHA-256 digest`);
    }
    if (!Number.isSafeInteger(fields.spendMicrounits) || fields.spendMicrounits < 0) throw new Error("spendMicrounits must be a non-negative safe integer");
    Object.assign(this, fields);
  }
}
