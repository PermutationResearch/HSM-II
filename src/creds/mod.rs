//! Credential management subsystem for HSM-II.
//!
//! ## Components
//!
//! | Module | Purpose |
//! |---|---|
//! | [`vault`] | SQLite-backed encrypted storage with Argon2id key derivation |
//! | [`scanner`] | Scan paths for plaintext secrets, duplicates, insecure permissions |
//! | [`broker`] | Materialise credentials as ephemeral env vars per-agent with TTL |
//! | [`verifier`] | Check credential validity before recommending re-auth |
//! | [`skill_gen`] | Generate SKILL.md contracts for agents and sub-agents |
//!
//! ## Quick start
//!
//! ```rust,no_run
//! use hyper_stigmergy::creds::vault::Vault;
//! use hyper_stigmergy::creds::broker::Broker;
//!
//! let vault = Vault::open(&Vault::default_path(), "my-passphrase").unwrap();
//! let broker = Broker::new(&vault);
//! let (session, env_vars) = broker.inject("ceo-agent", &["OPENAI_API_KEY"], 3600).unwrap();
//! println!("Session {} expires in {}s", session.id, session.ttl_remaining_secs());
//! for (k, v) in &env_vars {
//!     println!("export {k}=<redacted {}-char value>", v.len());
//! }
//! ```

pub mod broker;
pub mod scanner;
pub mod skill_gen;
pub mod vault;
pub mod verifier;
