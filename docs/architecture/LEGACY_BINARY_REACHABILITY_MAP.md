# Legacy Binary Reachability Map

This map records the Wave 2 quarantine boundary for the three catalog entries
classified as `legacy`. It is intentionally a reachability map, not a deletion
plan: the binaries remain available for explicit migration work while the
canonical default build cannot select them accidentally.

| Binary | Current reachability | Quarantine boundary | Replacement / evidence |
| --- | --- | --- | --- |
| `src/main.rs` (`hyper-stigmergy`) | Explicit Cargo target; requires historical RooDB, Ollama, and TUI features | Requires `legacy-binaries` | `src/bin/hsm_console.rs` is the default product run target |
| `src/bin/hypergraphd.rs` (`hypergraphd`) | Explicit Cargo target; requires historical RooDB | Requires `legacy-binaries` | `hsm_console` / `hsm_daemon` own current Company OS runtime paths |
| `src/bin/personal_agent.rs` (`personal_agent`) | Explicit Cargo target; requires historical Ollama, TUI, and Paperclip features | Requires `legacy-binaries` | Company OS AgentChat and governed worker paths |

The quarantine is effective when `cargo build`, `cargo run`, or `cargo --bins`
uses the default feature set: none of these targets is selected. An operator
must opt into the named `legacy-binaries` feature before a legacy target can be
compiled or run. The source catalog remains the authority for the full binary
inventory and retirement dates.
