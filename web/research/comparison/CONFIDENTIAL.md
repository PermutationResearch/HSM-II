# Optional confidential router adapter

This adapter is a third-party verification prototype, not the user's own
hardware-backed inference service. It is not wired into the deployed product.
The user's desired self-hosted path needs a compatible owned or rented
confidential-computing host, an independently verified workload measurement,
and a transport bound to that verification before it can be enabled.

`tinfoil.mjs` is an optional Node adapter. It uses the official `tinfoil@1.4.0`
SDK to verify the Tinfoil router and encrypt request bodies to its attested
key. Install that exact optional peer in the host before using it; ordinary
comparison and Sentinel calls do not require it. A Tinfoil API key and a
configured model are needed for inference.

`verifyTinfoilRouter()` verifies the public router without sending a prompt or
credential. `createTinfoilCall({ apiKey, model })` creates a comparison-model
call that verifies the router before sending and checks the SDK receipt again
after the response. Failed verification does not fall back to an ordinary
provider. The optional `clientFactory` is a trusted code-level test or host
seam; never populate it from an HTTP request or model output.

The receipt reports a **verified router and encrypted transport**. It is not
a per-request attestation of the selected model, a signature on the answer, or
proof that local chat storage or Sentinel runs inside the enclave. Research
Chat currently stores conversation data locally, and optional Sentinel
inspection sends selected context to the configured Sentinel service.

The comparison service accepts `requireVerified: true` only for routes its
trusted host registers in `confidentialProviders`. It rejects a mixed route
before invoking any model or inspector and requires an attested-transport
receipt for each answer and synthesis. Only register host-owned wrappers that
independently verify evidence and bind the actual request transport; never
register a provider merely because its response contains an `attestation`
field. Merely adding the adapter does not change the deployed UI or Hearth's
accounting routes.

The SDK's verification details and current limitations are described in the
[Tinfoil verification documentation](https://docs.tinfoil.sh/verification/verification-in-tinfoil).
