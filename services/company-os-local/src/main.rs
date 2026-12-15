mod browser;
mod health;
mod live;
mod pool_score;
mod router;
mod sandbox;
mod vm;
mod workspace;
use anyhow::{ensure, Result};
use serde_json::{json, Value};
use std::{
    io::{self, Read},
    path::PathBuf,
};

fn dispatch() -> Result<Value> {
    let mut request = String::new();
    io::stdin().take(2_000_001).read_to_string(&mut request)?;
    ensure!(request.len() <= 2_000_000, "Request too large");
    let input: Value = serde_json::from_str(&request)?;
    if input["op"] == "browse" {
        return live::run(&input);
    }
    if input["op"] == "health" {
        return health::run(input);
    }
    if input["op"] == "rank" {
        return router::rank(input);
    }
    let root = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or_else(|| anyhow::anyhow!("Missing local store"))?,
    );
    workspace::run(&root, input)
}
fn main() {
    let result = match dispatch() {
        Ok(data) => json!({"data":data}),
        Err(e) => json!({"error": e.to_string()}),
    };
    println!("{result}");
}
