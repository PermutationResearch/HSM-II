use companyos_device::{run_daemon, DevicePaths};
use std::{env, process::ExitCode};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() -> ExitCode {
    let once = env::args().skip(1).any(|arg| arg == "--once");
    let foreground = env::args().skip(1).any(|arg| arg == "--foreground");
    if !once && !foreground {
        eprintln!("companyos-daemon must be launched by the installed service definition (or with --foreground).");
        return ExitCode::from(2);
    }
    let paths = DevicePaths::from_environment();
    match run_daemon(&paths, VERSION, once) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Company OS daemon failed: {error}");
            ExitCode::from(1)
        }
    }
}
