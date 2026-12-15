#![cfg(target_os = "macos")]
use serde_json::{json, Value};
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn call(root: &Path, params: Value) -> Value {
    let mut input = json!({"company":"maple","task":"day1","workflow":"Order review","approval":"Owner review","goal":"Deliver on time","owner":"Me","brief":"Check dates","title":"Review orders"});
    input
        .as_object_mut()
        .unwrap()
        .extend(params.as_object().unwrap().clone());
    let mut proc = Command::new(env!("CARGO_BIN_EXE_company-local"))
        .arg(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    proc.stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let output = proc.wait_with_output().unwrap();
    assert!(output.status.success());
    serde_json::from_slice(&output.stdout).unwrap()
}

fn prepare(root: &Path) -> Value {
    let data = call(
        root,
        json!({"op":"prepare","mode":"clean","format":"text","source":"June 1\nJune 1\nJune 2"}),
    );
    assert_eq!(data["data"]["draft"]["output"], "June 1\nJune 2", "{data}");
    data["data"]["revision"].clone()
}

#[test]
fn restarted_process_resumes_exact_copy_and_rejects_stale_review() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let old = prepare(root);
    let change = call(
        root,
        json!({"op":"revise","revision":old,"output":"Call supplier"}),
    );
    let new = &change["data"]["revision"];
    assert_ne!(new, &old);
    assert!(call(root, json!({"op":"approve","revision":old}))["error"].is_string());
    assert!(call(
        root,
        json!({"op":"approve","revision":new,"approval":"Policy changed"})
    )["error"]
        .is_string());
    let approved = call(root, json!({"op":"approve","revision":new}));
    assert_eq!(approved["data"]["stage"], "approved", "{approved}");
    let saved = call(root, json!({"op":"load"}));
    assert_eq!(approved, saved);
    assert_eq!(saved["data"]["draft"]["output"], "Call supplier");
    assert_eq!(saved["data"]["draft"]["source"], "June 1\nJune 1\nJune 2");
    assert!(call(
        root,
        json!({"op":"discard","revision":saved["data"]["revision"]})
    )["error"]
        .is_string());
}

#[test]
fn approved_instruction_is_scoped_and_can_be_forgotten() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let rev = prepare(root);
    let saved = call(
        root,
        json!({"op":"approve","revision":rev,"instruction":"Include ETA"}),
    );
    assert_eq!(saved["data"]["instruction"], "Include ETA");
    let other = call(root, json!({"op":"load","company":"birch"}));
    assert_eq!(other["data"]["stage"], "empty");
    assert_eq!(other["data"]["instruction"], "");
    assert_eq!(
        call(
            root,
            json!({"op":"load","task":"day2","workflow":"Returns"})
        )["data"]["instruction"],
        ""
    );
    let next = call(
        root,
        json!({"op":"prepare","task":"day2","mode":"review","format":"text","source":"June 3"}),
    );
    assert!(next["data"]["draft"]["output"]
        .as_str()
        .unwrap()
        .contains("Include ETA"));
    let cleared = call(
        root,
        json!({"op":"forget","task":"new","instruction":"Include ETA"}),
    );
    assert_eq!(cleared["data"]["instruction"], "");
    assert_eq!(
        call(root, json!({"op":"load","task":"day2"}))["data"]["stale"],
        true
    );
}

#[test]
fn discard_leaves_no_pending_copy_and_rejects_arbitrary_paths() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let revision = prepare(root);
    assert_eq!(
        call(root, json!({"op":"discard","revision":revision}))["data"]["stage"],
        "empty"
    );
    assert!(call(root, json!({"op":"load","company":"../other"}))["error"].is_string());
    assert!(call(root, json!({"op":"prepare","path":"/tmp/file"}))["error"].is_string());
}

#[test]
fn revisiting_the_same_text_cannot_reactivate_an_old_review() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let original = prepare(root);
    let edited = call(
        root,
        json!({"op":"revise","revision":original,"output":"Corrected"}),
    );
    let restored = call(
        root,
        json!({"op":"revise","revision":edited["data"]["revision"],"output":"June 1\nJune 2"}),
    );
    assert_ne!(original, restored["data"]["revision"]);
    assert_eq!(restored["data"]["previous"], "Corrected");
    assert!(call(root, json!({"op":"approve","revision":original}))["error"].is_string());
}

#[test]
fn incomplete_model_handoff_keeps_the_original_working_copy() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let revision = prepare(root);
    let context = call(root, json!({"op":"context","revision":revision}));
    assert_eq!(context["data"]["records"], "June 1\nJune 1\nJune 2");
    let answer = call(
        root,
        json!({"op":"revise","revision":revision,"output":"Confirm dates","model":"local-test"}),
    );
    let output = answer["data"]["draft"]["output"].as_str().unwrap();
    assert!(output.starts_with("June 1\nJune 2\n"));
    assert!(output.ends_with("Confirm dates"));
    assert_eq!(answer["data"]["stage"], "review");
}

#[test]
fn employee_resumes_the_saved_procedure_and_requires_review() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let started = call(
        root,
        json!({"op":"assign","source":"Late A\nLate A\nOk B",
      "employee":{"role":"Dispatcher","procedure":"Report delays","steps":["clean","filter","draft","check"],"filter":"late"}}),
    );
    let first = &started["data"]["revision"];
    assert_eq!(started["data"]["prompt"]["work"], "Late A", "{started}");
    let resumed = call(
        root,
        json!({"op":"resumeJob","revision":first,
       "source":"replacement","employee":{"role":"Editor","procedure":"Replace","steps":["review"]}}),
    );
    assert_eq!(resumed["data"]["prompt"], started["data"]["prompt"]);
    let draft =
        json!({"op":"modelResult","revision":first,"output":"Ask about A","model":"Writer"});
    let check = call(root, draft.clone());
    assert_eq!(check["data"]["prompt"]["original"], "Late A\nLate A\nOk B");
    assert_eq!(check["data"]["prompt"]["work"], "Ask about A");
    assert!(call(root, draft)["error"].is_string());
    let second = &check["data"]["revision"];
    assert!(call(root, json!({"op":"approve","revision":second}))["error"].is_string());
    let reviewed = call(
        root,
        json!({"op":"modelResult","revision":second,"output":"Verify date","model":"Reader"}),
    );
    assert_eq!(reviewed["data"]["stage"], "review", "{reviewed}");
    let saved = call(root, json!({"op":"load"}));
    assert_eq!(
        saved["data"]["draft"]["output"],
        "Ask about A\n\nReview notes\nVerify date"
    );
}

#[test]
fn pending_assignment_is_scoped_and_cancellable() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let started = call(
        root,
        json!({"op":"assign","employee":{"role":"Buyer","procedure":"","steps":["draft"]}}),
    );
    assert_eq!(started["data"]["stage"], "pending", "{started}");
    let rev = &started["data"]["revision"];
    assert_eq!(
        call(root, json!({"op":"jobStatus","company":"other"}))["data"]["stage"],
        "empty"
    );
    assert!(call(
        root,
        json!({"op":"resumeJob","revision":rev,"brief":"changed"})
    )["error"]
        .is_string());
    assert!(call(root, json!({"op":"cancelJob","revision":"obsolete"}))["error"].is_string());
    assert_eq!(
        call(root, json!({"op":"cancelJob","revision":rev}))["data"]["stage"],
        "empty"
    );
    assert!(call(root, json!({"op":"resumeJob","revision":rev}))["error"].is_string());
}
