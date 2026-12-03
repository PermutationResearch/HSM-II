//! Deterministic compiler for inert, non-applicable Reading Diffs.
//!
//! A model may propose operations against original physical diff lines. Only
//! this compiler renders output, and every output row is either exact source,
//! a source-derived elision, or a fixed compiler-owned omission marker.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::company_os::review_manifest::{DiffManifest, DiffManifestHunk};

const SCHEMA: &str = "company-os.reading-diff/v1";
const BANNER: &str =
    "# Company OS Reading Diff — NON-APPLICABLE advisory projection; Full Diff is authoritative";
const MAX_OPERATIONS: usize = 8_192;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PhysicalLineRange {
    pub start_line: u32,
    pub end_line: u32,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FoldOperation {
    pub range: PhysicalLineRange,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ElideOperation {
    pub physical_line: u32,
    pub old_substring: String,
    pub keep_prefix_bytes: usize,
    pub keep_suffix_bytes: usize,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReadingPlanProposal {
    pub patch_digest: String,
    pub manifest_digest: String,
    pub summary: String,
    #[serde(default)]
    pub remove: Vec<PhysicalLineRange>,
    #[serde(default)]
    pub fold: Vec<FoldOperation>,
    #[serde(default)]
    pub elide: Vec<ElideOperation>,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
pub struct ReadingCompilerPolicy {
    /// Exact manifest file IDs for which a reviewed company policy permits
    /// compression despite deterministic sensitive-path classification.
    pub allow_sensitive_file_ids: BTreeSet<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CoordinateKind {
    Banner,
    Source,
    OmissionMarker,
    ElisionProjection,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct ReadingCoordinate {
    pub output_line: u32,
    pub original_start_line: Option<u32>,
    pub original_end_line: Option<u32>,
    pub kind: CoordinateKind,
    pub file_id: Option<String>,
    pub hunk_id: Option<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ReadingRetention {
    pub original_changed_rows: u32,
    pub retained_changed_rows: u32,
    pub original_files: usize,
    pub represented_files: usize,
    pub original_hunks: usize,
    pub represented_hunks: usize,
    pub retained_changed_ratio: f64,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct CompiledReadingDiff {
    pub schema: String,
    pub patch_digest: String,
    pub manifest_digest: String,
    pub summary: String,
    pub output: String,
    pub coordinate_map: Vec<ReadingCoordinate>,
    pub retention: ReadingRetention,
    pub non_applicable: bool,
    pub full_diff_authoritative: bool,
    pub sensitive_compression_used: bool,
    pub compiler_refusals: Vec<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ReadingDiffOutcome {
    Reading {
        projection: CompiledReadingDiff,
    },
    FullDiffFallback {
        patch_digest: String,
        refusal: String,
        reading_rendered: bool,
        full_diff_authoritative: bool,
    },
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct ReadingChunk {
    pub index: usize,
    pub file_ids: Vec<String>,
    pub hunk_ids: Vec<String>,
    pub changed_rows: u32,
    pub oversize_single_hunk: bool,
    pub global_move_prepass: bool,
    pub locality_loss_disclosed: bool,
}

#[derive(Clone, Debug)]
struct LineOwner<'a> {
    hunk: &'a DiffManifestHunk,
    file_id: &'a str,
    sensitive: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum OperationKind {
    Remove,
    Fold,
    Elide,
}

fn line_owners(manifest: &DiffManifest) -> BTreeMap<u32, LineOwner<'_>> {
    let file_by_id = manifest
        .files
        .iter()
        .map(|file| (file.id.as_str(), file))
        .collect::<BTreeMap<_, _>>();
    let mut owners = BTreeMap::new();
    for hunk in &manifest.hunks {
        if let Some(file) = file_by_id.get(hunk.file_id.as_str()) {
            for line in hunk.physical_start_line..=hunk.physical_end_line {
                owners.insert(
                    line,
                    LineOwner {
                        hunk,
                        file_id: &file.id,
                        sensitive: file.sensitive,
                    },
                );
            }
        }
    }
    owners
}

fn range_lines(range: &PhysicalLineRange) -> impl Iterator<Item = u32> {
    range.start_line..=range.end_line
}

fn validate_range<'a>(
    label: &str,
    range: &PhysicalLineRange,
    lines: &[&str],
    owners: &'a BTreeMap<u32, LineOwner<'a>>,
    policy: &ReadingCompilerPolicy,
) -> Result<&'a LineOwner<'a>, String> {
    if range.start_line == 0 || range.end_line < range.start_line {
        return Err(format!("{label} range is invalid"));
    }
    let owner = owners
        .get(&range.start_line)
        .ok_or_else(|| format!("{label} range starts outside a hunk"))?;
    for physical in range_lines(range) {
        let current = owners
            .get(&physical)
            .ok_or_else(|| format!("{label} range crosses non-hunk content"))?;
        if current.hunk.id != owner.hunk.id {
            return Err(format!("{label} range crosses hunk boundaries"));
        }
        let source = lines
            .get((physical - 1) as usize)
            .ok_or_else(|| format!("{label} range exceeds patch bytes"))?;
        if physical == owner.hunk.physical_start_line
            || !matches!(
                source.as_bytes().first(),
                Some(b'+') | Some(b'-') | Some(b' ')
            )
        {
            return Err(format!("{label} may target only hunk body rows"));
        }
    }
    if owner.sensitive && !policy.allow_sensitive_file_ids.contains(owner.file_id) {
        return Err(format!(
            "{label} attempts to compress sensitive file {} without explicit policy",
            owner.file_id
        ));
    }
    Ok(owner)
}

fn exact_move_groups(
    lines: &[&str],
    owners: &BTreeMap<u32, LineOwner<'_>>,
) -> BTreeMap<String, Vec<u32>> {
    let mut additions: BTreeMap<String, Vec<u32>> = BTreeMap::new();
    let mut deletions: BTreeMap<String, Vec<u32>> = BTreeMap::new();
    for physical in owners.keys().copied() {
        let Some(source) = lines.get((physical - 1) as usize) else {
            continue;
        };
        if source.len() <= 1 {
            continue;
        }
        match source.as_bytes()[0] {
            b'+' => additions
                .entry(source[1..].to_string())
                .or_default()
                .push(physical),
            b'-' => deletions
                .entry(source[1..].to_string())
                .or_default()
                .push(physical),
            _ => {}
        }
    }
    additions
        .into_iter()
        .filter_map(|(content, mut added)| {
            let mut deleted = deletions.get(&content)?.clone();
            added.append(&mut deleted);
            added.sort_unstable();
            Some((content, added))
        })
        .collect()
}

fn validate_move_symmetry(
    lines: &[&str],
    owners: &BTreeMap<u32, LineOwner<'_>>,
    affected: &BTreeMap<u32, OperationKind>,
) -> Result<(), String> {
    for (content, group) in exact_move_groups(lines, owners) {
        let kinds = group
            .iter()
            .filter_map(|line| affected.get(line).copied())
            .collect::<BTreeSet<_>>();
        if kinds.is_empty() {
            continue;
        }
        if kinds.len() != 1 || group.iter().any(|line| !affected.contains_key(line)) {
            return Err(format!(
                "exact move `{content}` must receive symmetric treatment on additions and deletions"
            ));
        }
    }
    Ok(())
}

fn indentation(body: &str) -> &str {
    &body[..body.len() - body.trim_start_matches([' ', '\t']).len()]
}

fn push_output(
    output: &mut Vec<String>,
    coordinates: &mut Vec<ReadingCoordinate>,
    text: String,
    kind: CoordinateKind,
    original: Option<(u32, u32)>,
    owner: Option<&LineOwner<'_>>,
) {
    output.push(text);
    coordinates.push(ReadingCoordinate {
        output_line: output.len() as u32,
        original_start_line: original.map(|value| value.0),
        original_end_line: original.map(|value| value.1),
        kind,
        file_id: owner.map(|value| value.file_id.to_string()),
        hunk_id: owner.map(|value| value.hunk.id.clone()),
    });
}

pub fn compile_reading_diff(
    patch: &str,
    manifest: &DiffManifest,
    proposal: ReadingPlanProposal,
    policy: &ReadingCompilerPolicy,
) -> Result<CompiledReadingDiff, String> {
    if proposal.patch_digest != manifest.patch_digest
        || proposal.manifest_digest != manifest.manifest_digest
    {
        return Err("reading plan does not match the exact patch and manifest digests".into());
    }
    if proposal.summary.trim().is_empty()
        || proposal.summary.len() > 4096
        || proposal.summary.chars().any(char::is_control)
    {
        return Err("reading summary must be 1..=4096 printable bytes".into());
    }
    let operation_count = proposal.remove.len() + proposal.fold.len() + proposal.elide.len();
    if operation_count > MAX_OPERATIONS {
        return Err("reading plan exceeds 8192 operations".into());
    }
    let lines = patch.split('\n').collect::<Vec<_>>();
    let owners = line_owners(manifest);
    let mut affected = BTreeMap::new();
    let mut ranges = Vec::<(PhysicalLineRange, OperationKind)>::new();
    for range in &proposal.remove {
        validate_range("remove", range, &lines, &owners, policy)?;
        ranges.push((range.clone(), OperationKind::Remove));
    }
    for fold in &proposal.fold {
        let owner = validate_range("fold", &fold.range, &lines, &owners, policy)?;
        if fold.range.end_line <= fold.range.start_line {
            return Err("fold requires at least two rows".into());
        }
        let first = lines[(fold.range.start_line - 1) as usize].as_bytes()[0];
        if !matches!(first, b'+' | b'-')
            || range_lines(&fold.range)
                .any(|line| lines[(line - 1) as usize].as_bytes()[0] != first)
        {
            return Err("fold rows must have one additions/deletions polarity".into());
        }
        if owner.hunk.id.is_empty() {
            return Err("fold hunk identity is invalid".into());
        }
        ranges.push((fold.range.clone(), OperationKind::Fold));
    }
    for elide in &proposal.elide {
        let range = PhysicalLineRange {
            start_line: elide.physical_line,
            end_line: elide.physical_line,
        };
        validate_range("elide", &range, &lines, &owners, policy)?;
        let source = lines[(elide.physical_line - 1) as usize];
        if !matches!(
            source.as_bytes().first(),
            Some(b'+') | Some(b'-') | Some(b' ')
        ) {
            return Err("elision target is not a diff body row".into());
        }
        let body = &source[1..];
        let matches = body.match_indices(&elide.old_substring).collect::<Vec<_>>();
        if elide.old_substring.is_empty() || matches.len() != 1 {
            return Err("elision old_substring must occur exactly once in the source row".into());
        }
        if elide.keep_prefix_bytes + elide.keep_suffix_bytes >= elide.old_substring.len()
            || !elide
                .old_substring
                .is_char_boundary(elide.keep_prefix_bytes)
            || !elide
                .old_substring
                .is_char_boundary(elide.old_substring.len() - elide.keep_suffix_bytes)
        {
            return Err("elision prefix/suffix bounds do not omit a valid UTF-8 substring".into());
        }
        ranges.push((range, OperationKind::Elide));
    }
    ranges.sort_by_key(|(range, _)| (range.start_line, range.end_line));
    for pair in ranges.windows(2) {
        if pair[1].0.start_line <= pair[0].0.end_line {
            return Err("reading operations overlap".into());
        }
    }
    for (range, kind) in &ranges {
        for line in range_lines(range) {
            affected.insert(line, *kind);
        }
    }
    validate_move_symmetry(&lines, &owners, &affected)?;

    let range_by_start = ranges
        .iter()
        .map(|entry| (entry.0.start_line, entry))
        .collect::<BTreeMap<_, _>>();
    let elide_by_line = proposal
        .elide
        .iter()
        .map(|entry| (entry.physical_line, entry))
        .collect::<BTreeMap<_, _>>();
    let mut output = Vec::new();
    let mut coordinate_map = Vec::new();
    push_output(
        &mut output,
        &mut coordinate_map,
        BANNER.into(),
        CoordinateKind::Banner,
        None,
        None,
    );
    let mut physical = 1_u32;
    let mut retained_changed_rows = 0_u32;
    let mut represented_files = BTreeSet::new();
    let mut represented_hunks = BTreeSet::new();
    while (physical as usize) <= lines.len() {
        if let Some((range, kind)) = range_by_start.get(&physical).copied() {
            let owner = owners.get(&physical);
            let count = range.end_line - range.start_line + 1;
            match kind {
                OperationKind::Remove => push_output(
                    &mut output,
                    &mut coordinate_map,
                    format!(
                        "… {count} diff line{} omitted …",
                        if count == 1 { "" } else { "s" }
                    ),
                    CoordinateKind::OmissionMarker,
                    Some((range.start_line, range.end_line)),
                    owner,
                ),
                OperationKind::Fold => {
                    let source = lines[(physical - 1) as usize];
                    let prefix = &source[..1];
                    let indent = indentation(&source[1..]);
                    push_output(
                        &mut output,
                        &mut coordinate_map,
                        format!("{prefix}{indent}… {count} same-polarity lines folded …"),
                        CoordinateKind::OmissionMarker,
                        Some((range.start_line, range.end_line)),
                        owner,
                    );
                }
                OperationKind::Elide => {
                    let operation = elide_by_line[&physical];
                    let source = lines[(physical - 1) as usize];
                    let body = &source[1..];
                    let start = body.find(&operation.old_substring).unwrap();
                    let old = &operation.old_substring;
                    let projected = format!(
                        "{}{}…{}{}",
                        &body[..start],
                        &old[..operation.keep_prefix_bytes],
                        &old[old.len() - operation.keep_suffix_bytes..],
                        &body[start + old.len()..]
                    );
                    push_output(
                        &mut output,
                        &mut coordinate_map,
                        format!("{}{}", &source[..1], projected),
                        CoordinateKind::ElisionProjection,
                        Some((physical, physical)),
                        owner,
                    );
                    if matches!(source.as_bytes().first(), Some(b'+') | Some(b'-')) {
                        retained_changed_rows += 1;
                    }
                }
            }
            physical = range.end_line + 1;
            continue;
        }
        if affected.contains_key(&physical) {
            physical += 1;
            continue;
        }
        let source = lines[(physical - 1) as usize];
        let owner = owners.get(&physical);
        if owner.is_some() && matches!(source.as_bytes().first(), Some(b'+') | Some(b'-')) {
            retained_changed_rows += 1;
        }
        if let Some(owner) = owner {
            represented_files.insert(owner.file_id.to_string());
            represented_hunks.insert(owner.hunk.id.clone());
        }
        push_output(
            &mut output,
            &mut coordinate_map,
            source.to_string(),
            CoordinateKind::Source,
            Some((physical, physical)),
            owner,
        );
        physical += 1;
    }
    let retained_changed_ratio = if manifest.changed_rows == 0 {
        1.0
    } else {
        retained_changed_rows as f64 / manifest.changed_rows as f64
    };
    Ok(CompiledReadingDiff {
        schema: SCHEMA.into(),
        patch_digest: manifest.patch_digest.clone(),
        manifest_digest: manifest.manifest_digest.clone(),
        summary: proposal.summary,
        output: output.join("\n"),
        coordinate_map,
        retention: ReadingRetention {
            original_changed_rows: manifest.changed_rows,
            retained_changed_rows,
            original_files: manifest.files.len(),
            represented_files: represented_files.len(),
            original_hunks: manifest.hunks.len(),
            represented_hunks: represented_hunks.len(),
            retained_changed_ratio,
        },
        non_applicable: true,
        full_diff_authoritative: true,
        sensitive_compression_used: proposal
            .remove
            .iter()
            .chain(proposal.fold.iter().map(|fold| &fold.range))
            .any(|range| {
                owners
                    .get(&range.start_line)
                    .is_some_and(|owner| owner.sensitive)
            })
            || proposal.elide.iter().any(|elide| {
                owners
                    .get(&elide.physical_line)
                    .is_some_and(|owner| owner.sensitive)
            }),
        compiler_refusals: vec![],
    })
}

pub fn compile_reading_diff_or_fallback(
    patch: &str,
    manifest: &DiffManifest,
    proposal: ReadingPlanProposal,
    policy: &ReadingCompilerPolicy,
) -> ReadingDiffOutcome {
    match compile_reading_diff(patch, manifest, proposal, policy) {
        Ok(projection) => ReadingDiffOutcome::Reading { projection },
        Err(refusal) => ReadingDiffOutcome::FullDiffFallback {
            patch_digest: manifest.patch_digest.clone(),
            refusal,
            reading_rendered: false,
            full_diff_authoritative: true,
        },
    }
}

pub fn structural_reading_chunks(
    manifest: &DiffManifest,
    max_changed_rows: u32,
) -> Result<Vec<ReadingChunk>, String> {
    if max_changed_rows == 0 {
        return Err("reading chunk bound must be positive".into());
    }
    let mut chunks = Vec::new();
    let mut current_hunks = Vec::new();
    let mut current_files = BTreeSet::new();
    let mut current_rows = 0_u32;
    for hunk in &manifest.hunks {
        let rows = hunk.additions.saturating_add(hunk.deletions);
        if !current_hunks.is_empty() && current_rows.saturating_add(rows) > max_changed_rows {
            chunks.push((
                std::mem::take(&mut current_hunks),
                std::mem::take(&mut current_files),
                current_rows,
                false,
            ));
            current_rows = 0;
        }
        current_files.insert(hunk.file_id.clone());
        current_hunks.push(hunk.id.clone());
        current_rows = current_rows.saturating_add(rows);
        if rows > max_changed_rows {
            chunks.push((
                std::mem::take(&mut current_hunks),
                std::mem::take(&mut current_files),
                current_rows,
                true,
            ));
            current_rows = 0;
        }
    }
    if !current_hunks.is_empty() {
        chunks.push((current_hunks, current_files, current_rows, false));
    }
    let locality_loss = chunks.len() > 1;
    Ok(chunks
        .into_iter()
        .enumerate()
        .map(
            |(index, (hunk_ids, files, changed_rows, oversize))| ReadingChunk {
                index,
                file_ids: files.into_iter().collect(),
                hunk_ids,
                changed_rows,
                oversize_single_hunk: oversize,
                global_move_prepass: true,
                locality_loss_disclosed: locality_loss,
            },
        )
        .collect())
}

#[cfg(test)]
#[path = "reading_diff/tests.rs"]
mod tests;
