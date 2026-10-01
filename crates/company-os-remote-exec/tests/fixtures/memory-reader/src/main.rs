//! Reads the sandbox memory projection, probes that it is read-only, and
//! leaves memory proposals (one valid, one malformed, one symlink).

use std::env;
use std::fs::{self, OpenOptions};
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("sleep") {
        thread::sleep(Duration::from_secs(60));
        return;
    }
    let memory = PathBuf::from(env::var("COMPANYOS_MEMORY_DIR").expect("memory dir"));
    let proposals = PathBuf::from(env::var("COMPANYOS_PROPOSALS_DIR").expect("proposals dir"));
    let projection = fs::read_to_string(memory.join("projection.json")).expect("read projection");

    println!("args={}", args.join(","));
    println!(
        "sees_entry={}",
        projection.contains("Invoices over 5k need two approvers")
    );
    let create = fs::write(memory.join("tamper.txt"), "x");
    println!(
        "memory_create={}",
        if create.is_ok() { "allowed" } else { "denied" }
    );
    let overwrite = OpenOptions::new()
        .write(true)
        .open(memory.join("projection.json"));
    println!(
        "projection_overwrite={}",
        if overwrite.is_ok() {
            "allowed"
        } else {
            "denied"
        }
    );

    fs::write(
        proposals.join("001-lesson.json"),
        r#"{"kind":"lesson","content":"Vendor X invoices arrive on the 3rd","cites":["mem-1"]}"#,
    )
    .expect("write proposal");
    fs::write(proposals.join("002-malformed.json"), "not json").expect("write malformed");
    std::os::unix::fs::symlink("/etc/hosts", proposals.join("003-symlink.json"))
        .expect("write symlink");
}
