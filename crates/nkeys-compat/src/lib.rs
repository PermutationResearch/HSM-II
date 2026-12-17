//! Expose the two signing types used by asupersync. All encoding, key handling
//! and signature verification stay in upstream nkeys.
pub use nkeys_upstream::{KeyPair, KeyPairType};
