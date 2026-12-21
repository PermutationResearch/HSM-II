//! Replay a list of nonempty source files supplied on stdin. See bench/hashline.md.
use std::hint::black_box;
use std::io::{self, Write};
use std::time::Instant;

use hsm_hashline::{
    apply_edit, apply_edit_for_publish, take_snapshot, AnchorRef, EditOp, EditPolicy, EditRequest,
    Snapshot,
};

fn prepare(path: &str, bytes: &[u8], policy: &EditPolicy) -> (Snapshot, EditRequest) {
    let snapshot = take_snapshot(path, bytes, 1, "lease", &policy.snapshot).unwrap();
    let line = &snapshot.lines[snapshot.lines.len() / 2];
    let request = EditRequest {
        path: path.to_owned(),
        expected_file_digest: snapshot.file_digest.clone(),
        expected_generation: 1,
        fence: "lease".into(),
        ops: vec![EditOp::InsertBefore {
            at: AnchorRef {
                line: line.number,
                anchor: line.anchor.clone(),
            },
            lines: vec!["// Review this section.".into()],
        }],
    };
    (snapshot, request)
}

fn main() -> io::Result<()> {
    let mut args = std::env::args().skip(1);
    let mode = args.next().expect("pass oracle or sample count");
    let publish = match args.next().as_deref() {
        Some("--publish") => true,
        None => false,
        _ => panic!("expected --publish or no option"),
    };
    let mut files = Vec::new();
    for path in io::stdin().lines() {
        let path = path?;
        let bytes = std::fs::read(&path)?;
        files.push((path, bytes));
    }
    assert!(!files.is_empty());
    let mut out = io::BufWriter::new(io::stdout().lock());
    if mode == "oracle" {
        // Include every field of both snapshots, the changed bytes and proof.
        for (path, bytes) in &files {
            let policy = EditPolicy::default();
            let (snapshot, request) = prepare(path, bytes, &policy);
            let full = apply_edit(bytes, 1, "lease", &request, &policy).unwrap();
            let lean = apply_edit_for_publish(bytes, 1, "lease", &request, &policy).unwrap();
            assert_eq!(lean.new_bytes, full.new_bytes, "{path}");
            assert_eq!(lean.proof, full.proof, "{path}");
            writeln!(out, "{:?}", (snapshot, full))?;
        }
        return out.flush();
    }
    let samples: usize = mode.parse().expect("positive sample count");
    assert!(samples > 0);
    writeln!(out, "sample,path,lines,ns")?;
    let mut rows = Vec::with_capacity(files.len());
    for sample in 0..=samples {
        rows.clear();
        for (path, bytes) in &files {
            let start = Instant::now();
            let policy = EditPolicy::default();
            let (snapshot, request) = prepare(path, bytes, &policy);
            if publish {
                black_box(apply_edit_for_publish(bytes, 1, "lease", &request, &policy).unwrap());
            } else {
                black_box(apply_edit(bytes, 1, "lease", &request, &policy).unwrap());
            }
            let lines = snapshot.lines.len();
            drop(black_box(snapshot));
            drop(request);
            rows.push((path, lines, start.elapsed().as_nanos()));
        }
        if sample > 0 {
            for (path, lines, ns) in &rows {
                writeln!(out, "{sample},{path},{lines},{ns}")?;
            }
            out.flush()?;
        }
    }
    Ok(())
}
