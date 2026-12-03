//! Optional account, model, and speech adapters. The core starts none of them.

pub mod accounts;
pub mod extraction;
pub mod oauth;
pub mod providers;
pub mod transcription;
pub mod transport;

pub use accounts::{Account, AccountStore, CredentialRef, Provider};
pub use extraction::ApiExtractor;
pub use transcription::{ApiTranscriber, LocalWhisper, Transcriber, Transcript};
