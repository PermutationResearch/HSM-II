mod common;

use common::Fixture;
use serde_json::{json, Value};
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn command(f: &Fixture) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_code-index"));
    command.arg("--root").arg(&f.root).arg("--db").arg(f.db());
    command
}

#[test]
fn an_agent_can_search_and_grep_over_mcp() {
    let f = Fixture::new(&[("src/a.rs", "fn say_hello() {}\n")]);
    std::fs::write(f.dir.path().join("secret.txt"), "outside marker").unwrap();
    let mut child = command(&f)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let call = |id: u32, name: &str, arguments: Value| {
        json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
               "params": {"name": name, "arguments": arguments}})
    };
    let requests = [
        json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
        call(2, "code_search", json!({"query": "hello"})),
        call(3, "code_grep", json!({"pattern": "say_"})),
        call(4, "code_grep", json!({"pattern": "marker", "path": "../"})),
        call(
            5,
            "code_grep",
            json!({"pattern": "marker", "path": f.dir.path()}),
        ),
        call(6, "code_index_status", json!({})),
    ];
    let mut stdin = child.stdin.take().unwrap();
    for request in &requests {
        writeln!(stdin, "{request}").unwrap();
    }
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let replies: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), 7, "the notification gets no reply");
    assert_eq!(replies[1]["result"]["tools"].as_array().unwrap().len(), 3);
    let text = |i: usize| {
        replies[i]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert!(text(2).contains("src/a.rs:1-1"), "{}", text(2));
    assert_eq!(text(3), "src/a.rs:1: fn say_hello() {}\n");
    for i in [4, 5] {
        assert_eq!(replies[i]["result"]["isError"], true, "{}", replies[i]);
        assert!(!text(i).contains("outside marker"));
    }
    assert!(text(6).contains("\"files\": 1"), "{}", text(6));
}

#[test]
fn watch_picks_up_an_edit() {
    let f = Fixture::new(&[("a.rs", "fn first() {}\n")]);
    let mut watcher = command(&f)
        .args(["watch", "--interval-secs", "1"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let store = f.store();
    let root_hash = || {
        let namespace = store.namespace(&f.root).unwrap()?;
        Some(store.status(namespace, "fake").unwrap().root_hash)
    };
    let wait_for_change = |from: Option<String>| {
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            let now = root_hash();
            if now.is_some() && now != from {
                return now;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        None
    };
    let first = wait_for_change(None);
    f.write("a.rs", "fn second() {}\n");
    let second = first.clone().and_then(|hash| wait_for_change(Some(hash)));
    watcher.kill().unwrap();
    watcher.wait().unwrap();
    assert!(first.is_some(), "never indexed");
    assert!(second.is_some(), "edit never indexed");
}
