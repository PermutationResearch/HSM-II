//! A single-purpose Linux init. Only numeric line indexes and totals return
//! over the serial port. Records are in the disposable RAM filesystem.
#![cfg(target_os = "linux")]
use std::{collections::BTreeMap, fs, io::Write};

fn main() {
    assert_eq!(std::process::id(), 1);
    let records = fs::read_to_string("/records").expect("missing input");
    let mut groups = BTreeMap::new();
    for (i, line) in records.lines().enumerate() {
        if !line.trim().is_empty() {
            groups.entry(line.trim()).or_insert((i, 0usize)).1 += 1;
        }
    }
    println!("BEGIN-TALLY");
    for (index, count) in groups.values() {
        println!("{index} {count}");
    }
    println!("END-TALLY");
    std::io::stdout().flush().unwrap();
    // Linux musl reboot(2) with RB_POWER_OFF. This init only runs as PID 1
    // in the disposable guest. No host command or guest shell is installed.
    extern "C" {
        fn reboot(cmd: i32) -> i32;
    }
    unsafe {
        reboot(0x4321fedc);
    }
}
