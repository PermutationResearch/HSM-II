# Owned confidential inference: integration contract

This is a contract for the requested self-hosted route, not an implementation
or a claim that the current Hearth VM is confidential hardware. A normal VM,
TLS certificate, signed JSON response or unverified quote is insufficient.

`scripts/attestation_host_readiness.py` is a read-only, standard-library probe
for guest device visibility. Its result is always `not_verified`: seeing a
device is not proof that attestation, GPU protection or inference works. Run it
inside the intended guest, not only on the physical host.

1. Run the inference gateway and the model workload inside a supported
   confidential VM. If inference uses a GPU, verify the GPU's confidential
   mode and evidence as well as the CPU evidence. Record the exact image,
   model and runtime versions in the release manifest.
2. The client creates a fresh challenge and obtains a hardware quote and the
   gateway's transport key. A trusted, locally configured vendor verifier
   validates the quote's signature, certificate chain, collateral,
   revocation and TCB status. Compare signed measurements against an
   owner-approved policy and verify the challenge and key binding inside the
   signed evidence. Fail closed on missing, stale or mismatched evidence.
3. Bind the encrypted request to the verified key using a documented,
   independently reviewed transport protocol. The response receipt must say
   exactly which hardware, workload and transport properties were verified;
   it must not claim that model weights or a response signature were verified
   unless the evidence actually binds them.
4. Research Chat must present the distinction between the encrypted enclave
   hop and local conversation storage. Sentinel inspection is optional and
   sends the selected text to the configured Sentinel service, which is a
   separate trust boundary. `requireVerified` in the comparison service is a
   host-controlled gate; no confidential provider is currently registered.
5. Hearth must bind the approved route and attestation policy to the exact
   approved comparison, keep all calls inside its reservation and accounting
   path, and refuse a missing or changed verification policy. Do not route a
   Hearth comparison directly through the Research MCP service to bypass that
   path.

Before enabling the route, test a real quote from the chosen hardware, a real
encrypted inference, and rejection of a stale challenge, changed key, wrong
measurement, revoked or unacceptable TCB, unavailable verifier and ordinary
model fallback. Scripted verifiers can test the gate but cannot establish the
hardware or transport properties. A valid production policy and a suitable
host are required to complete those tests.
