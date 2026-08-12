# HSM Extension WASI Component Runtime

An opt-in, fail-closed sandbox for pure-computation universal extensions.

The pure runtime admits WebAssembly Components only after proving their root
import set is empty. The governed constructor admits exactly one versioned
`hsm:extension-host/operations@1.0.0` instance containing
`invoke(string) -> string`; Company OS supplies that callback and retains all
tenant, principal, run, extension-version, generation, grant, and token
authority outside guest memory. The callback accepts only the closed
`state_get` DTO, rejects unknown fields, and requires a typed response with the
same request ID. Both modes instantiate with no WASI linker. It
bounds fuel, epoch execution, wall time, linear memory, tables, instances,
request frames, and response frames. Cancellation is bound to the exact
invocation ID and a runtime-local, strictly increasing attempt generation. The
exported `handle` function receives and returns the canonical lifecycle JSON
envelope.

Any component importing WASI, filesystem, network, environment, clocks, random,
credentials, PostgreSQL, or another host interface is rejected at admission.
Production binding of the callback to the canonical Company OS host dispatcher
remains a separate integration slice; this crate does not mint or decode tokens.
