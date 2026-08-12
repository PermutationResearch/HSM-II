# HSM Extension SDK for Rust

Credential-free helpers for the governed HSM extension lifecycle contract.
The SDK constructs, bounds, and correlates lifecycle envelopes; it cannot mint
capability tokens, access Company OS storage, or bypass host policy.

Run conformance with `cargo test -p hsm-extension-sdk`.
