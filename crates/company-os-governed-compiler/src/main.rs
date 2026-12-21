//! Offline candidate authoring interface. No database credentials or network access are used.

use company_os_governed_compiler::{compile_json, describe_model};
use serde_json::json;
use std::io::{self, Read};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args == ["--model"] {
        println!("{}", describe_model());
        return ExitCode::SUCCESS;
    }
    if !args.is_empty() {
        eprintln!("usage: company-os-governed-compiler [--model]; otherwise read JSON from stdin");
        return ExitCode::from(2);
    }
    let mut input = String::new();
    if let Err(error) = io::stdin().read_to_string(&mut input) {
        eprintln!("cannot read compilation input: {error}");
        return ExitCode::from(2);
    }
    match compile_json(&input) {
        Ok(candidate) => match serde_json::to_string_pretty(&candidate) {
            Ok(output) => {
                println!("{output}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("cannot serialize compilation candidate: {error}");
                ExitCode::FAILURE
            }
        },
        Err(error) => {
            println!(
                "{}",
                json!({"status": "refused", "code": error.code(), "message": error.to_string()})
            );
            ExitCode::from(2)
        }
    }
}
