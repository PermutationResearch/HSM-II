//! Head-to-head: hashline anchors vs. `str_replace`, on real source files.
//!
//! `str_replace` — find an exact substring, swap it — is the edit format most
//! agent harnesses ship. Its correctness rests entirely on the old string being
//! unique in the file at apply time. This harness measures what happens when it
//! is not, and what each format costs to emit.
//!
//! The point is not that one format wins. Hashline trades liveness for safety:
//! it refuses on *any* concurrent change to the file, including changes that
//! could not have affected the target. That cost is measured here too, in the
//! `drift_unrelated` scenario, because a benchmark that only reports the wins
//! is marketing.
//!
//! Run it:
//!   cargo test -p hsm-hashline --test edit_format_differential -- --nocapture
//!
//! Set `HSM_HASHLINE_BENCH_OUT=<path>` to also write the markdown table.

use hsm_hashline::{
    apply_edit, take_snapshot, AnchorRef, EditOp, EditPolicy, EditRequest, Snapshot, SnapshotPolicy,
};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

const GEN: u64 = 1;
const FENCE: &str = "bench-fence";
/// Appended to the target line. Chosen so it can never occur in the corpus.
const EDIT_MARKER: &str = " // hsm-hashline-bench";
/// Lines of context each side for the context-carrying `str_replace` variant.
const CONTEXT_LINES: usize = 2;
/// Targets sampled per file. Spread across the file rather than clustered.
const TARGETS_PER_FILE: usize = 8;
const MIN_FILE_LINES: usize = 20;
const MAX_FILE_LINES: usize = 2_000;

// ── Formats under test ───────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Format {
    /// Bare line as the old string, first match wins. What a harness does when
    /// it does not check for ambiguity.
    StrReplaceFirst,
    /// Bare line, but refuses when the old string is not unique. Safer, and
    /// pays for it by refusing work it could have done.
    StrReplaceStrict,
    /// Target plus CONTEXT_LINES either side, first match wins. What a careful
    /// agent emits, and what the token cost of care looks like.
    StrReplaceContext,
    /// Line number + adaptive hash anchor, with the authority chain in front.
    Hashline,
}

impl Format {
    fn label(self) -> &'static str {
        match self {
            Self::StrReplaceFirst => "str_replace (bare, first match)",
            Self::StrReplaceStrict => "str_replace (bare, strict)",
            Self::StrReplaceContext => "str_replace (±2 lines context)",
            Self::Hashline => "hashline (anchored)",
        }
    }

    const ALL: [Format; 4] = [
        Format::StrReplaceFirst,
        Format::StrReplaceStrict,
        Format::StrReplaceContext,
        Format::Hashline,
    ];
}

/// What an application attempt did. `SilentWrong` is the only outcome that
/// corrupts a file without telling anyone.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Outcome {
    Correct,
    SilentWrong,
    Rejected,
}

// ── str_replace reference implementation ─────────────────────────────────────

/// Faithful `str_replace`: exact substring search over the whole file, no
/// normalization, no fuzzy matching. `strict` refuses a non-unique old string
/// instead of taking the first hit.
fn str_replace(current: &str, old: &str, new: &str, strict: bool) -> Option<String> {
    let matches = current.matches(old).count();
    if matches == 0 {
        return None;
    }
    if strict && matches > 1 {
        return None;
    }
    Some(current.replacen(old, new, 1))
}

// ── Corpus ───────────────────────────────────────────────────────────────────

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("crates/hsm-hashline has a repo root two levels up")
        .to_path_buf()
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    // Sorted so the corpus, and therefore every number below, is deterministic.
    let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            if path.file_name().is_some_and(|name| name == "target") {
                continue;
            }
            collect_rs_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

struct CorpusFile {
    /// Repo-relative, slash-separated — hashline validates paths and rejects
    /// anything non-normalized.
    path: String,
    lines: Vec<String>,
}

fn load_corpus() -> Vec<CorpusFile> {
    let root = repo_root();
    let mut paths = Vec::new();
    collect_rs_files(&root.join("crates"), &mut paths);

    let mut corpus = Vec::new();
    for path in paths {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        // Trailing-newline handling is a hashline feature, not what this
        // harness is measuring; keep the corpus to plain LF-terminated files.
        if !text.ends_with('\n') || text.contains('\r') {
            continue;
        }
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        if lines.len() < MIN_FILE_LINES || lines.len() > MAX_FILE_LINES {
            continue;
        }
        let Ok(rel) = path.strip_prefix(&root) else {
            continue;
        };
        corpus.push(CorpusFile {
            path: rel.to_string_lossy().replace('\\', "/"),
            lines,
        });
    }
    corpus
}

fn render(lines: &[String]) -> String {
    let mut text = lines.join("\n");
    text.push('\n');
    text
}

/// Target lines spread across the file. Blank and whitespace-only lines are
/// skipped: they are duplicated everywhere, which would let the harness
/// manufacture ambiguity that no real edit would hit.
fn target_lines(lines: &[String]) -> Vec<usize> {
    let stride = (lines.len() / TARGETS_PER_FILE).max(1);
    (0..lines.len())
        .step_by(stride)
        .filter(|&index| !lines[index].trim().is_empty())
        .take(TARGETS_PER_FILE)
        .collect()
}

// ── Payload accounting ───────────────────────────────────────────────────────

/// Bytes the model has to emit for one single-line replacement.
///
/// Bytes, not tokens: they correlate closely for source text but are not the
/// same unit, and no tokenizer is vendored here. The ratio is the point.
fn payload_bytes(format: Format, lines: &[String], target: usize, replacement: &str) -> usize {
    match format {
        Format::StrReplaceFirst | Format::StrReplaceStrict => {
            lines[target].len() + replacement.len()
        }
        Format::StrReplaceContext => {
            let (start, end) = context_window(lines, target);
            // Old block and new block both carry the context, twice over.
            2 * lines[start..=end]
                .iter()
                .map(|l| l.len() + 1)
                .sum::<usize>()
                + replacement.len()
                - lines[target].len()
        }
        Format::Hashline => {
            // Two anchors ("1234:a1b2c3d4") plus the new content. The unchanged
            // context is never retyped, which is the whole mechanism.
            2 * 13 + replacement.len()
        }
    }
}

fn context_window(lines: &[String], target: usize) -> (usize, usize) {
    let start = target.saturating_sub(CONTEXT_LINES);
    let end = (target + CONTEXT_LINES).min(lines.len() - 1);
    (start, end)
}

// ── Applying one edit in each format ─────────────────────────────────────────

fn hashline_snapshot(file: &CorpusFile) -> Option<Snapshot> {
    take_snapshot(
        &file.path,
        render(&file.lines).as_bytes(),
        GEN,
        FENCE,
        &SnapshotPolicy::default(),
    )
    .ok()
}

/// Applies the edit built against `base` to `current`, and classifies the
/// result against `intended_target` — the index the target line occupies in
/// `current`, or `None` when drift invalidated the premise and the only
/// non-corrupting outcome is refusal.
fn attempt(
    format: Format,
    file: &CorpusFile,
    snapshot: &Snapshot,
    target: usize,
    current_lines: &[String],
    intended_target: Option<usize>,
) -> Outcome {
    let replacement = format!("{}{}", file.lines[target], EDIT_MARKER);
    let current_text = render(current_lines);

    let produced: Option<String> = match format {
        Format::StrReplaceFirst | Format::StrReplaceStrict => str_replace(
            &current_text,
            &file.lines[target],
            &replacement,
            format == Format::StrReplaceStrict,
        ),
        Format::StrReplaceContext => {
            let (start, end) = context_window(&file.lines, target);
            let old_block = render_block(&file.lines[start..=end]);
            let mut new_lines = file.lines[start..=end].to_vec();
            new_lines[target - start] = replacement.clone();
            str_replace(&current_text, &old_block, &render_block(&new_lines), false)
        }
        Format::Hashline => {
            let anchor = AnchorRef {
                line: snapshot.lines[target].number,
                anchor: snapshot.lines[target].anchor.clone(),
            };
            let request = EditRequest {
                path: file.path.clone(),
                expected_file_digest: snapshot.file_digest.clone(),
                expected_generation: GEN,
                fence: FENCE.to_owned(),
                ops: vec![EditOp::ReplaceRange {
                    start: anchor.clone(),
                    end: anchor,
                    lines: vec![replacement.clone()],
                }],
            };
            apply_edit(
                current_text.as_bytes(),
                GEN,
                FENCE,
                &request,
                &EditPolicy::default(),
            )
            .ok()
            .map(|outcome| String::from_utf8(outcome.new_bytes).expect("utf-8 in, utf-8 out"))
        }
    };

    let Some(produced) = produced else {
        return Outcome::Rejected;
    };
    let Some(intended_index) = intended_target else {
        // The premise was invalid; anything applied went somewhere unintended.
        return Outcome::SilentWrong;
    };
    let mut expected = current_lines.to_vec();
    expected[intended_index] = replacement;
    if produced == render(&expected) {
        Outcome::Correct
    } else {
        Outcome::SilentWrong
    }
}

fn render_block(lines: &[String]) -> String {
    let mut block = lines.join("\n");
    block.push('\n');
    block
}

// ── Scenarios ────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Scenario {
    /// No drift, target line unique. The baseline both formats should ace.
    Clean,
    /// No drift, but the target line's text occurs elsewhere in the file —
    /// `}`, `    Ok(())`, a repeated `use`. Extremely common in real code.
    DuplicateLine,
    /// A comment was appended to the target line before apply. The old string
    /// survives as a substring, which is precisely when substring search is
    /// most dangerous — it matches, and mangles the line it matched.
    DriftTargetAppended,
    /// The target line was rewritten before apply, so the old string is gone.
    /// Substring search fails cleanly here; this is the fair half of the pair.
    DriftTargetRewritten,
    /// A copy of the target line appeared *above* it before apply.
    DriftDuplicateIntroduced,
    /// An unrelated line changed. The target is untouched and still unique —
    /// applying here is correct, and refusing is a real cost.
    DriftUnrelated,
}

impl Scenario {
    fn label(self) -> &'static str {
        match self {
            Self::Clean => "clean (no drift, unique target)",
            Self::DuplicateLine => "duplicate_line (target text repeats)",
            Self::DriftTargetAppended => "drift_target_appended (old text survives)",
            Self::DriftTargetRewritten => "drift_target_rewritten (old text gone)",
            Self::DriftDuplicateIntroduced => "drift_duplicate_introduced",
            Self::DriftUnrelated => "drift_unrelated (target untouched)",
        }
    }

    const ALL: [Scenario; 6] = [
        Scenario::Clean,
        Scenario::DuplicateLine,
        Scenario::DriftTargetAppended,
        Scenario::DriftTargetRewritten,
        Scenario::DriftDuplicateIntroduced,
        Scenario::DriftUnrelated,
    ];
}

/// Builds the post-drift file and says where the target ended up.
/// `None` for the index means the premise is gone and refusal is the only
/// non-corrupting outcome.
fn drift(
    scenario: Scenario,
    lines: &[String],
    target: usize,
) -> Option<(Vec<String>, Option<usize>)> {
    // Counted as a substring of the whole file, because that is what
    // `str_replace` searches. Exact line equality would miss the common case
    // where a line is a substring of a more-indented one — `    Ok(())` inside
    // `        Ok(())` — which is a real first-match trap.
    let occurrences = render(lines).matches(&lines[target]).count();
    match scenario {
        Scenario::Clean => (occurrences == 1).then(|| (lines.to_vec(), Some(target))),
        Scenario::DuplicateLine => {
            // The target text is not unique in the file. Whether first-match
            // lands wrong is exactly what the trial measures.
            (occurrences > 1).then(|| (lines.to_vec(), Some(target)))
        }
        Scenario::DriftTargetAppended => {
            if occurrences != 1 {
                return None;
            }
            let mut drifted = lines.to_vec();
            drifted[target] = format!("{} // changed by someone else", lines[target]);
            Some((drifted, None))
        }
        Scenario::DriftTargetRewritten => {
            if occurrences != 1 {
                return None;
            }
            let mut drifted = lines.to_vec();
            // Indentation preserved, content replaced: the old string is gone
            // from the file entirely.
            let indent: String = lines[target]
                .chars()
                .take_while(|c| c.is_whitespace())
                .collect();
            drifted[target] = format!("{indent}// rewritten by someone else");
            Some((drifted, None))
        }
        Scenario::DriftDuplicateIntroduced => {
            if occurrences != 1 || target == 0 {
                return None;
            }
            let mut drifted = lines.to_vec();
            // The copy lands above the target, so first-match finds it first.
            drifted.insert(0, lines[target].clone());
            Some((drifted, Some(target + 1)))
        }
        Scenario::DriftUnrelated => {
            if occurrences != 1 {
                return None;
            }
            // The target must stay substring-unique after the drift, or this
            // stops being an "unrelated" change.
            // Change a line far from the target, keeping the line count and the
            // target's uniqueness intact.
            let other = if target + 5 < lines.len() {
                target + 5
            } else if target >= 5 {
                target - 5
            } else {
                return None;
            };
            if lines[other].trim().is_empty() {
                return None;
            }
            let mut drifted = lines.to_vec();
            drifted[other] = format!("{} // unrelated", lines[other]);
            // If the edit elsewhere happened to make the target text ambiguous,
            // the change was not unrelated after all — drop the trial rather
            // than score str_replace against a mislabelled scenario.
            if render(&drifted).matches(&lines[target]).count() != 1 {
                return None;
            }
            Some((drifted, Some(target)))
        }
    }
}

// ── Tally ────────────────────────────────────────────────────────────────────

#[derive(Default, Clone, Copy)]
struct Tally {
    correct: usize,
    silent_wrong: usize,
    rejected: usize,
}

impl Tally {
    fn record(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Correct => self.correct += 1,
            Outcome::SilentWrong => self.silent_wrong += 1,
            Outcome::Rejected => self.rejected += 1,
        }
    }

    fn total(&self) -> usize {
        self.correct + self.silent_wrong + self.rejected
    }

    fn pct(&self, part: usize) -> f64 {
        if self.total() == 0 {
            0.0
        } else {
            100.0 * part as f64 / self.total() as f64
        }
    }
}

fn record_scenarios(
    file: &CorpusFile,
    snapshot: &Snapshot,
    target: usize,
    tallies: &mut BTreeMap<(Scenario, Format), Tally>,
) {
    for scenario in Scenario::ALL {
        let Some((current, intended)) = drift(scenario, &file.lines, target) else {
            continue;
        };
        for format in Format::ALL {
            let outcome = attempt(format, file, snapshot, target, &current, intended);
            tallies
                .entry((scenario, format))
                .or_default()
                .record(outcome);
        }
    }
}

#[test]
fn hashline_vs_str_replace_differential() {
    let corpus = load_corpus();
    assert!(
        corpus.len() >= 20,
        "corpus too small to mean anything: {} files",
        corpus.len()
    );

    let mut tallies: BTreeMap<(Scenario, Format), Tally> = BTreeMap::new();
    let mut payload: BTreeMap<Format, (usize, usize)> = BTreeMap::new();
    let mut corpus_lines = 0usize;
    // How often each format's locator is unambiguous before any drift. This is
    // the assumption str_replace makes silently and hashline makes structurally.
    let (mut targets, mut bare_unique, mut context_unique) = (0usize, 0usize, 0usize);

    for file in &corpus {
        corpus_lines += file.lines.len();
        let Some(snapshot) = hashline_snapshot(file) else {
            continue;
        };
        let text = render(&file.lines);
        for target in target_lines(&file.lines) {
            let replacement = format!("{}{}", file.lines[target], EDIT_MARKER);
            targets += 1;
            if text.matches(&file.lines[target]).count() == 1 {
                bare_unique += 1;
            }
            let (start, end) = context_window(&file.lines, target);
            if text
                .matches(&render_block(&file.lines[start..=end]))
                .count()
                == 1
            {
                context_unique += 1;
            }
            for format in Format::ALL {
                let entry = payload.entry(format).or_default();
                entry.0 += payload_bytes(format, &file.lines, target, &replacement);
                entry.1 += 1;
            }
            record_scenarios(file, &snapshot, target, &mut tallies);
        }
    }

    let report = render_report(
        &corpus,
        corpus_lines,
        &tallies,
        &payload,
        (targets, bare_unique, context_unique),
    );
    println!("{report}");
    if let Ok(path) = std::env::var("HSM_HASHLINE_BENCH_OUT") {
        std::fs::write(&path, &report).expect("write benchmark report");
        println!("report written to {path}");
    }

    // ── Invariants the numbers must satisfy ──────────────────────────────────

    // The claim in lib.rs: anchors are locators, the authority chain is what
    // makes the edit safe. Nothing hashline applies may land anywhere but the
    // intended line, in any scenario.
    for scenario in Scenario::ALL {
        if let Some(tally) = tallies.get(&(scenario, Format::Hashline)) {
            assert_eq!(
                tally.silent_wrong,
                0,
                "hashline silently mis-applied {} of {} edits in {:?}",
                tally.silent_wrong,
                tally.total(),
                scenario
            );
        }
    }

    // A harness that never triggers the failure it claims to measure is not
    // measuring anything. Both ambiguity scenarios must actually corrupt
    // first-match str_replace.
    for scenario in [Scenario::DuplicateLine, Scenario::DriftDuplicateIntroduced] {
        let tally = tallies
            .get(&(scenario, Format::StrReplaceFirst))
            .unwrap_or_else(|| panic!("no {scenario:?} trials were generated"));
        assert!(
            tally.silent_wrong > 0,
            "{scenario:?} produced no str_replace corruption — the scenario is not exercising anything"
        );
    }

    // Hashline does the work when the premise holds.
    for scenario in [Scenario::Clean, Scenario::DuplicateLine] {
        let tally = &tallies[&(scenario, Format::Hashline)];
        assert_eq!(
            tally.correct,
            tally.total(),
            "hashline failed to apply {} of {} valid {:?} edits",
            tally.total() - tally.correct,
            tally.total(),
            scenario
        );
    }
}

fn render_report(
    corpus: &[CorpusFile],
    corpus_lines: usize,
    tallies: &BTreeMap<(Scenario, Format), Tally>,
    payload: &BTreeMap<Format, (usize, usize)>,
    preconditions: (usize, usize, usize),
) -> String {
    let (targets, bare_unique, context_unique) = preconditions;
    let pct = |part: usize| 100.0 * part as f64 / targets.max(1) as f64;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "\n# hashline vs str_replace — differential\n\nCorpus: {} files, {} lines, from `crates/`. {} sampled edit targets.\n",
        corpus.len(),
        corpus_lines,
        targets
    );
    let _ = writeln!(
        out,
        "## Locator uniqueness, before any drift\n\n\
         The share of targets where the locator identifies exactly one site. \
         This is the precondition `str_replace` assumes without checking.\n\n\
         | locator | unambiguous |\n|---|---:|\n\
         | bare line as old string | {:.1}% |\n\
         | ±{} lines of context | {:.1}% |\n\
         | line number + hash anchor | 100.0% (by construction) |\n",
        pct(bare_unique),
        CONTEXT_LINES,
        pct(context_unique)
    );

    for scenario in Scenario::ALL {
        let Some(any) = tallies.get(&(scenario, Format::Hashline)) else {
            continue;
        };
        let _ = writeln!(
            out,
            "## {}\n\n{} trials\n\n| format | correct | silent wrong | rejected |\n|---|---:|---:|---:|",
            scenario.label(),
            any.total()
        );
        for format in Format::ALL {
            let tally = tallies
                .get(&(scenario, format))
                .copied()
                .unwrap_or_default();
            let _ = writeln!(
                out,
                "| {} | {:.1}% | {:.1}% | {:.1}% |",
                format.label(),
                tally.pct(tally.correct),
                tally.pct(tally.silent_wrong),
                tally.pct(tally.rejected),
            );
        }
        out.push('\n');
    }

    let _ = writeln!(
        out,
        "## Emitted bytes per single-line replacement\n\n| format | mean bytes | vs hashline |\n|---|---:|---:|"
    );
    let hashline_mean = payload
        .get(&Format::Hashline)
        .map(|(sum, n)| *sum as f64 / *n as f64)
        .unwrap_or(1.0);
    for format in Format::ALL {
        let (sum, n) = payload.get(&format).copied().unwrap_or((0, 1));
        let mean = sum as f64 / n as f64;
        let _ = writeln!(
            out,
            "| {} | {:.1} | {:+.0}% |",
            format.label(),
            mean,
            100.0 * (mean - hashline_mean) / hashline_mean
        );
    }
    out
}
