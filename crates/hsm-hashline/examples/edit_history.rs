//! Retain one history at a time. See bench/hashline.md for inputs and commands.
use std::hint::black_box;
use std::io::{self, Write};
use std::time::Instant;

use hsm_hashline::{
    apply_edit, apply_edit_shared, take_snapshot, AnchorRef, EditOp, EditPolicy, EditRequest,
    SharedSnapshot, Snapshot,
};

const EDITS: usize = 12;

fn operation(step: usize, at: AnchorRef) -> EditOp {
    let lines = vec![format!("// Revision {step} — reviewed")];
    match step % 4 {
        0 => EditOp::InsertBefore { at, lines },
        1 | 2 => EditOp::ReplaceRange {
            start: at.clone(),
            end: at,
            lines,
        },
        _ => EditOp::DeleteRange {
            start: at.clone(),
            end: at,
        },
    }
}

enum Version {
    Owned(Snapshot),
    Shared(SharedSnapshot),
}

impl Version {
    fn len(&self) -> usize {
        match self {
            Self::Owned(v) => v.lines.len(),
            Self::Shared(v) => v.line_count(),
        }
    }

    fn request(&self, step: usize, index: usize, path: &str) -> EditRequest {
        let (digest, at) = match self {
            Self::Owned(v) => {
                let line = &v.lines[index];
                (
                    v.file_digest.clone(),
                    AnchorRef {
                        line: line.number,
                        anchor: line.anchor.clone(),
                    },
                )
            }
            Self::Shared(v) => (
                v.file_digest().to_owned(),
                v.line(u32::try_from(index + 1).unwrap()).unwrap().1,
            ),
        };
        EditRequest {
            path: path.to_owned(),
            expected_file_digest: digest,
            expected_generation: 1,
            fence: "lease".into(),
            ops: vec![operation(step, at)],
        }
    }
}

fn replay(path: &str, input: &[u8], oracle: bool, shared: bool) -> usize {
    let policy = EditPolicy::default();
    let mut bytes = input.to_owned();
    let mut history = Vec::with_capacity(EDITS + 1);
    history.push(if shared {
        Version::Shared(SharedSnapshot::new(path, &bytes, 1, "lease", &policy.snapshot).unwrap())
    } else {
        Version::Owned(take_snapshot(path, &bytes, 1, "lease", &policy.snapshot).unwrap())
    });
    let initial_lines = history[0].len();
    for step in 0..EDITS {
        let previous = history.last().unwrap();
        let index = (step * 7919 + initial_lines / 2) % previous.len();
        let request = previous.request(step, index, path);
        let (next_bytes, proof, next) = match previous {
            Version::Owned(_) => {
                let result = apply_edit(&bytes, 1, "lease", &request, &policy).unwrap();
                (
                    result.new_bytes,
                    result.proof,
                    Version::Owned(result.new_snapshot),
                )
            }
            Version::Shared(v) => {
                let (result, next) =
                    apply_edit_shared(v, &bytes, 1, "lease", &request, &policy).unwrap();
                if oracle {
                    let full = apply_edit(&bytes, 1, "lease", &request, &policy).unwrap();
                    assert_eq!(result.new_bytes, full.new_bytes);
                    assert_eq!(result.proof, full.proof);
                    assert_eq!(next.to_snapshot(), full.new_snapshot);
                }
                (result.new_bytes, result.proof, Version::Shared(next))
            }
        };
        if oracle {
            println!("{proof:?}");
        }
        black_box(&proof);
        bytes = next_bytes;
        history.push(next);
    }
    if oracle {
        for version in &history {
            match version {
                Version::Owned(v) => println!("{v:?}"),
                Version::Shared(v) => println!("{:?}", v.to_snapshot()),
            }
        }
    }
    drop(black_box((bytes, history)));
    initial_lines
}

fn main() -> io::Result<()> {
    let mode = std::env::args()
        .nth(1)
        .expect("pass oracle or sample count");
    let shared = match std::env::args().nth(2).as_deref() {
        None => false,
        Some("--shared") => true,
        _ => panic!("expected --shared or no option"),
    };
    let oracle = mode == "oracle";
    let samples = if oracle {
        0
    } else {
        mode.parse::<usize>().unwrap()
    };
    assert!(oracle || samples > 0);
    let mut files = Vec::new();
    for path in io::stdin().lines() {
        let path = path?;
        let bytes = std::fs::read(&path)?;
        assert!(!bytes.is_empty());
        files.push((path, bytes));
    }
    assert!(!files.is_empty());
    let mut out = io::BufWriter::new(io::stdout().lock());
    if !oracle {
        writeln!(out, "sample,path,lines,ns")?;
    }
    for sample in 0..=samples {
        for (path, input) in &files {
            let start = Instant::now();
            let lines = replay(path, input, oracle, shared);
            let ns = start.elapsed().as_nanos();
            if sample > 0 {
                writeln!(out, "{sample},{path},{lines},{ns}")?;
            }
        }
        out.flush()?;
    }
    Ok(())
}
