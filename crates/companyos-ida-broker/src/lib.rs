//! Optional, local IDA host broker. No Company OS ledger authority lives here.

#[cfg(unix)]
#[expect(unsafe_code, reason = "peer credentials and effective uid via libc")]
mod unix;

#[cfg(unix)]
pub use unix::{request, run, BrokerConfig, HostControl, IdaLauncher, Launcher};
