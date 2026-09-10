use std::env;
use std::fs;
use std::hint::black_box;
use std::path::PathBuf;
use std::process;
use std::time::Instant;

use company_os_core::workflow_definition::compile_workflow_markdown;

const COMPILES_PER_SAMPLE: u128 = 1_024;

fn usage() -> ! {
    eprintln!("usage: company-os-workflow-benchmark --fixture PATH --samples N");
    process::exit(2);
}

fn parse_args() -> (PathBuf, usize) {
    let mut fixture = None;
    let mut samples = None;
    let mut args = env::args().skip(1);

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--fixture" => fixture = args.next().map(PathBuf::from),
            "--samples" => samples = args.next().and_then(|value| value.parse::<usize>().ok()),
            _ => usage(),
        }
    }

    let fixture = fixture.unwrap_or_else(|| usage());
    let samples = samples
        .filter(|count| *count > 0)
        .unwrap_or_else(|| usage());
    (fixture, samples)
}

fn compile_once(source: &str) {
    let compiled = compile_workflow_markdown(black_box(source)).unwrap_or_else(|diagnostics| {
        eprintln!("benchmark fixture failed to compile: {diagnostics:?}");
        process::exit(1);
    });
    black_box(compiled.content_hash());
    black_box(compiled.canonical_json());
}

fn main() {
    let (fixture, samples) = parse_args();
    let source = fs::read_to_string(&fixture).unwrap_or_else(|error| {
        eprintln!("cannot read {}: {error}", fixture.display());
        process::exit(1);
    });

    // One discarded warmup brings parser allocations and code pages into the
    // steady state. All measured iterations stay in this single-threaded
    // process, so startup, Cargo, and linker time never enter the metric.
    for _ in 0..COMPILES_PER_SAMPLE {
        compile_once(&source);
    }

    for _ in 0..samples {
        let started = Instant::now();
        for _ in 0..COMPILES_PER_SAMPLE {
            compile_once(&source);
        }
        println!("{}", started.elapsed().as_nanos() / COMPILES_PER_SAMPLE);
    }
}
