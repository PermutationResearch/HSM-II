# HSM Extension WASI Component Runtime

An opt-in, fail-closed sandbox for pure-computation universal extensions.

The runtime admits WebAssembly Components only after proving their root import
set is empty, then instantiates them with no WASI linker or host imports. It
bounds fuel, epoch execution, wall time, linear memory, tables, instances,
request frames, and response frames. Cancellation is bound to the exact
invocation ID and a runtime-local, strictly increasing attempt generation. The
exported `handle` function receives and returns the canonical lifecycle JSON
envelope.

Mediated Company OS host imports remain a later slice. Until they exist, any
component importing WASI, filesystem, network, environment, clocks, random,
credentials, PostgreSQL, or another host interface is rejected at admission.
