//! Runs inside a microVM and reports what it can reach. Built by
//! `tests/vibemon.rs` with rustc alone, so it has no dependencies.

use std::ffi::{c_char, c_int, CString};
use std::fs;
use std::net::{SocketAddr, TcpStream};
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

extern "C" {
    fn getuid() -> u32;
    fn mkfifo(path: *const c_char, mode: u32) -> c_int;
}

fn names(directory: &str) -> String {
    let mut names: Vec<String> = fs::read_dir(directory)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names.join(",")
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let host_path = match args.next().as_deref() {
        Some("sleep") => {
            thread::sleep(Duration::from_secs(60));
            return ExitCode::SUCCESS;
        }
        Some(path) => path.to_owned(),
        None => return ExitCode::from(2),
    };
    let memory = std::env::var("COMPANYOS_MEMORY_DIR").expect("memory dir");
    let proposals = std::env::var("COMPANYOS_PROPOSALS_DIR").expect("proposals dir");
    let projection = format!("{memory}/projection.json");

    // SAFETY: getuid cannot fail.
    println!("uid={}", unsafe { getuid() });
    println!("root={}", names("/"));
    // The kernel lists its unconnected virtual interfaces too; only a real
    // card has a device behind it.
    let cards = names("/sys/class/net")
        .split(',')
        .filter(|name| fs::metadata(format!("/sys/class/net/{name}/device")).is_ok())
        .count();
    println!("network_cards={cards}");
    let outside = SocketAddr::from(([1, 1, 1, 1], 443));
    println!(
        "network_connect={}",
        TcpStream::connect_timeout(&outside, Duration::from_secs(2)).is_ok()
    );
    println!("host_path={}", fs::metadata(&host_path).is_ok());
    println!("workspace_write={}", fs::write("note.txt", "x").is_ok());
    println!(
        "memory_read={}",
        fs::read_to_string(&projection).is_ok_and(|text| text.contains("two approvers"))
    );
    println!("memory_write={}", fs::write(&projection, "x").is_ok());
    println!("server_write={}", fs::write("/init", "x").is_ok());

    fs::write(
        format!("{proposals}/001-lesson.json"),
        r#"{"kind":"lesson","content":"from the guest","cites":["mem-1"]}"#,
    )
    .expect("write proposal");
    let pipe = CString::new(format!("{proposals}/002-pipe.json")).expect("path");
    // SAFETY: `pipe` is NUL-terminated.
    assert_eq!(unsafe { mkfifo(pipe.as_ptr(), 0o600) }, 0);
    ExitCode::from(7)
}
