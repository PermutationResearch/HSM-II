//! Optional, local IDA host broker. No Company OS ledger authority lives here.

#[cfg(unix)]
mod unix;

#[cfg(unix)]
pub use unix::{request, run, BrokerConfig, HostControl, IdaLauncher, Launcher};
