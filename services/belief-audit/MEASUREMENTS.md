# Native size and speed

Measured 2026-11-16 on this Mac (macOS arm64, Rust 1.99.0). Release profile:
`opt-level=s`, thin LTO, one codegen unit, stripped symbols, panic abort.
These are local measurements, not cross-machine latency guarantees.

## Current core and ingestion builds

Rebuilt after adding account sync, raw-history extraction and transcription:

| Variant                                          |          Native executable | Warm help median | Warm help p95 |
| ------------------------------------------------ | -------------------------: | ---------------: | ------------: |
| Bundled SQLite core                              | 1,726,192 bytes (1.65 MiB) |          2.52 ms |       3.02 ms |
| Bundled SQLite + ingestion + integrations + HTTP | 2,506,080 bytes (2.39 MiB) |          3.24 ms |       4.09 ms |

Each measurement includes process launch and uses 100 warm invocations. First
observed launches were 412.05 ms and 163.32 ms respectively. The binaries exclude
the host's curl, whisper-cli, ffmpeg and model weights. Local speech is optional;
API transcription requires no local speech model. No model is downloaded by the tool.

The all-feature release also transcribed an eight-second synthetic call using
real whisper.cpp inference with `ggml-tiny.en.bin`. The CLI retained one source,
two timed segments, the audio digest, and five grounded statement receipts.
Replay returned all five dimensions as Assumed and commercial status unknown:
the spoken promise to pay did not become payment authority. This verifies the
local audio-to-ledger path; provider/OAuth/API contracts use local HTTP fixtures,
and no live customer accounts were connected.

Current source and binary digests, startup samples and speech provenance:

- [Core build](measurements/macos-arm64-core-bundled.json)
- [All-feature build](measurements/macos-arm64-integrations-http.json)
- [Local speech proof](measurements/local-speech.json)

## Earlier core baseline

The following measurements preceded the optional ingestion adapters. They remain
the evidence for the original host-linked and HTTP-core variants and disk workload.

| Variant               |          Native executable | Warm help median | Warm help p95 |
| --------------------- | -------------------------: | ---------------: | ------------: |
| Host SQLite, no HTTP  |    708,432 bytes (692 KiB) |          1.66 ms |       1.84 ms |
| Bundled SQLite + HTTP | 1,778,160 bytes (1.70 MiB) |          1.75 ms |       1.95 ms |

Startup includes process launch. Each warm result uses 100 invocations. The
first observed invocation was 393 ms for the host-linked binary and 63 ms for
the self-contained binary; it is reported separately in the JSON evidence.
The self-contained binary links only macOS libSystem; the smaller variant also
links `/usr/lib/libsqlite3.dylib`. Neither needs an interpreter or async runtime.
A closed empty database occupies 28,672 bytes (28 KiB).

The self-contained build was also measured with 10,000 receipts containing
512-byte source excerpts, real disk, and production WAL/FULL synchronization:

| Operation                                        |                      Result |
| ------------------------------------------------ | --------------------------: |
| Open/create log                                  |                     4.56 ms |
| One atomic batch append                          | 275.63 ms (27.56 µs/record) |
| Full receipt-verified replay                     |                   335.25 ms |
| Main database while open                         |            16,625,664 bytes |
| WAL / shared-memory sidecars while open          |   16,764,312 / 65,536 bytes |
| Peak process RSS during the complete measurement |  100,614,144 bytes (96 MiB) |

The replay returns all source excerpts and hashes all eligible evidence; it
materializes that full response. Streaming export through `visit_records`
avoids retaining the whole log. WAL space may coexist with the database until
checkpoint/close; the sidecars above are not additional retained source history.
The benchmark creates and removes only its own database files.

Evidence includes binary SHA-256 digests:

- [Self-contained build](measurements/macos-arm64-bundled-http.json)
- [Host-linked build](measurements/macos-arm64-system.json)

Reproduce using `examples/measure.rs` and `examples/footprint.rs` as shown in
the README. First-launch times vary substantially from warm invocation times;
compare like workloads and build variants.
