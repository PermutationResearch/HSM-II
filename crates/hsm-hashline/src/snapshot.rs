//! Versioned file snapshots with adaptive collision-free line anchors.
//!
//! First-party clean-room implementation of bead `hsm-io9`'s snapshot model.
//! Short line-hash prefixes are prompt-efficient LOCATORS ONLY; authority
//! comes from the full domain-separated file digest plus the workspace
//! generation and lease fence the caller binds at apply time.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::HashlineError;

/// Domain separator for whole-file digests. Versioned so a future format
/// change cannot silently collide with digests journaled under this one.
const FILE_DIGEST_DOMAIN: &[u8] = b"hsm-hashline-file-v1\0";
/// Domain separator for per-line anchor hashes.
const LINE_HASH_DOMAIN: &[u8] = b"hsm-hashline-line-v1\0";

/// Shortest anchor prefix offered to the model, in hex chars.
const MIN_ANCHOR_LEN: usize = 4;
/// Full SHA-256 hex length; the adaptive search is guaranteed to terminate
/// here because distinct contents have distinct full hashes.
const MAX_ANCHOR_LEN: usize = 64;

/// Size bounds for snapshot creation. Every limit fails closed.
#[derive(Clone, Copy, Debug)]
pub struct SnapshotPolicy {
    pub max_bytes: usize,
    pub max_lines: usize,
}

impl Default for SnapshotPolicy {
    fn default() -> Self {
        Self {
            max_bytes: 2 * 1024 * 1024,
            max_lines: 100_000,
        }
    }
}

/// Newline convention observed in the snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NewlineKind {
    Lf,
    Crlf,
    /// Both conventions present. Preserved per line on edit; inserted lines
    /// use LF (documented, deterministic).
    Mixed,
    /// Zero or one line with no terminator observed; inserted lines use LF.
    None,
}

/// One line of the snapshot: 1-based number, adaptive hash-prefix anchor,
/// and the content (without terminator) the anchor commits to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineAnchor {
    pub number: u32,
    pub anchor: String,
    pub content: String,
}

/// Bounded versioned snapshot of one workspace file.
///
/// `generation` and `fence` are opaque authority tokens supplied by the
/// governed workspace boundary (Company OS file leases, bead
/// `hsm-agent-file-leases-vnz`); this crate never mints them, it only
/// requires them to match at apply time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    /// Normalized repository-relative path (validated, never fixed up).
    pub path: String,
    pub newline: NewlineKind,
    /// Whether the file ends with a line terminator. Preserved by edits.
    pub trailing_newline: bool,
    /// Full domain-separated SHA-256 of the raw bytes, hex.
    pub file_digest: String,
    /// Workspace/repository generation this snapshot was taken under.
    pub generation: u64,
    /// Successor-safe lease fence token.
    pub fence: String,
    /// Anchor prefix length (hex chars) in effect for this snapshot.
    pub anchor_len: u8,
    pub lines: Vec<LineAnchor>,
}

/// Internal parsed line: content bytes plus its own terminator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RawLine {
    pub content: String,
    pub terminator: Terminator,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Terminator {
    Lf,
    Crlf,
    None,
}

impl Terminator {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::Crlf => "\r\n",
            Self::None => "",
        }
    }
}

/// Validates a normalized repository-relative path. Fail-closed: this
/// REJECTS rather than fixes up, unlike the workspace layer's lenient
/// `parse_rel_path` — a caller sending a non-normalized path to an edit API
/// is a bug, not an inconvenience.
pub fn validate_path(path: &str) -> Result<(), HashlineError> {
    let reject = |reason: &str| {
        Err(HashlineError::InvalidPath {
            path: path.to_owned(),
            reason: reason.to_owned(),
        })
    };
    if path.is_empty() {
        return reject("empty path");
    }
    if path.contains('\\') {
        return reject("backslash separators are not normalized");
    }
    if path.starts_with('/') {
        return reject("path must be repository-relative, not absolute");
    }
    if path.ends_with('/') {
        return reject("trailing slash");
    }
    if path.contains('\0') {
        return reject("NUL byte in path");
    }
    for component in path.split('/') {
        match component {
            "" => return reject("empty component (double slash)"),
            "." | ".." => return reject("relative traversal component"),
            _ => {}
        }
    }
    Ok(())
}

/// Full domain-separated file digest over raw bytes, hex-encoded.
#[must_use]
pub fn file_digest(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(FILE_DIGEST_DOMAIN);
    hasher.update(bytes);
    hex(&hasher.finalize())
}

/// Full per-line hash (content without terminator), hex-encoded.
#[must_use]
pub fn line_hash(content: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(LINE_HASH_DOMAIN);
    hasher.update(content.as_bytes());
    hex(&hasher.finalize())
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Splits raw bytes into lines preserving each line's own terminator.
///
/// Invalid UTF-8 is rejected outright (explicit policy per the bead's
/// acceptance criteria): editing bytes we cannot faithfully re-encode is how
/// content gets corrupted silently.
pub(crate) fn split_lines(bytes: &[u8]) -> Result<Vec<RawLine>, HashlineError> {
    let text = std::str::from_utf8(bytes).map_err(|error| HashlineError::InvalidUtf8 {
        offset: error.valid_up_to(),
    })?;
    let mut lines = Vec::new();
    let mut start = 0_usize;
    let raw = text.as_bytes();
    let mut index = 0_usize;
    while index < raw.len() {
        if raw[index] == b'\n' {
            let (content_end, terminator) = if index > start && raw[index - 1] == b'\r' {
                (index - 1, Terminator::Crlf)
            } else {
                (index, Terminator::Lf)
            };
            lines.push(RawLine {
                content: text[start..content_end].to_owned(),
                terminator,
            });
            start = index + 1;
        }
        index += 1;
    }
    if start < raw.len() {
        lines.push(RawLine {
            content: text[start..].to_owned(),
            terminator: Terminator::None,
        });
    }
    Ok(lines)
}

pub(crate) fn newline_kind(lines: &[RawLine]) -> NewlineKind {
    let mut saw_lf = false;
    let mut saw_crlf = false;
    for line in lines {
        match line.terminator {
            Terminator::Lf => saw_lf = true,
            Terminator::Crlf => saw_crlf = true,
            Terminator::None => {}
        }
    }
    match (saw_lf, saw_crlf) {
        (true, true) => NewlineKind::Mixed,
        (true, false) => NewlineKind::Lf,
        (false, true) => NewlineKind::Crlf,
        (false, false) => NewlineKind::None,
    }
}

/// Smallest even prefix length in `[MIN_ANCHOR_LEN, MAX_ANCHOR_LEN]` such
/// that no two DISTINCT line contents share a prefix. Lines with identical
/// content share their full hash by construction and are disambiguated by
/// line number, so they do not force the length up.
pub(crate) fn adaptive_anchor_len(hashes: &[String]) -> usize {
    let mut distinct: Vec<&str> = hashes.iter().map(String::as_str).collect();
    distinct.sort_unstable();
    distinct.dedup();
    let mut len = MIN_ANCHOR_LEN;
    while len < MAX_ANCHOR_LEN {
        let mut seen: Vec<&str> = Vec::with_capacity(distinct.len());
        let mut collided = false;
        for hash in &distinct {
            let prefix = &hash[..len];
            if seen.contains(&prefix) {
                collided = true;
                break;
            }
            seen.push(prefix);
        }
        if !collided {
            return len;
        }
        len += 2;
    }
    MAX_ANCHOR_LEN
}

/// Builds a bounded versioned snapshot of `bytes`.
///
/// # Errors
///
/// Rejects invalid paths, invalid UTF-8, and files exceeding the policy
/// bounds; never truncates silently.
pub fn take_snapshot(
    path: &str,
    bytes: &[u8],
    generation: u64,
    fence: &str,
    policy: &SnapshotPolicy,
) -> Result<Snapshot, HashlineError> {
    validate_path(path)?;
    if bytes.len() > policy.max_bytes {
        return Err(HashlineError::TooLarge {
            what: "file bytes",
            actual: bytes.len(),
            limit: policy.max_bytes,
        });
    }
    let raw_lines = split_lines(bytes)?;
    if raw_lines.len() > policy.max_lines {
        return Err(HashlineError::TooLarge {
            what: "file lines",
            actual: raw_lines.len(),
            limit: policy.max_lines,
        });
    }
    let hashes: Vec<String> = raw_lines
        .iter()
        .map(|line| line_hash(&line.content))
        .collect();
    let anchor_len = adaptive_anchor_len(&hashes);
    let trailing_newline = raw_lines
        .last()
        .is_none_or(|line| line.terminator != Terminator::None);
    let lines = raw_lines
        .iter()
        .zip(&hashes)
        .enumerate()
        .map(|(index, (line, hash))| LineAnchor {
            number: u32::try_from(index + 1).unwrap_or(u32::MAX),
            anchor: hash[..anchor_len].to_owned(),
            content: line.content.clone(),
        })
        .collect();
    Ok(Snapshot {
        path: path.to_owned(),
        newline: newline_kind(&raw_lines),
        trailing_newline,
        file_digest: file_digest(bytes),
        generation,
        fence: fence.to_owned(),
        anchor_len: u8::try_from(anchor_len).unwrap_or(u8::MAX),
        lines,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        adaptive_anchor_len, newline_kind, split_lines, take_snapshot, validate_path, NewlineKind,
        SnapshotPolicy, Terminator,
    };
    use crate::HashlineError;

    #[test]
    fn path_validation_fails_closed() {
        for bad in [
            "",
            "/etc/passwd",
            "a/../b",
            "./a",
            "a//b",
            "a\\b",
            "a/",
            "a\0b",
            "..",
        ] {
            assert!(validate_path(bad).is_err(), "accepted: {bad:?}");
        }
        for good in [
            "a.rs",
            "src/lib.rs",
            "dir with space/f.txt",
            "übercode/mod.rs",
        ] {
            assert!(validate_path(good).is_ok(), "rejected: {good:?}");
        }
    }

    #[test]
    fn line_splitting_preserves_terminators_and_final_unterminated_line() {
        let lines = split_lines(b"a\nb\r\nc").unwrap();
        assert_eq!(lines.len(), 3);
        assert_eq!(
            (lines[0].content.as_str(), lines[0].terminator),
            ("a", Terminator::Lf)
        );
        assert_eq!(
            (lines[1].content.as_str(), lines[1].terminator),
            ("b", Terminator::Crlf)
        );
        assert_eq!(
            (lines[2].content.as_str(), lines[2].terminator),
            ("c", Terminator::None)
        );
        assert_eq!(newline_kind(&lines), NewlineKind::Mixed);
    }

    #[test]
    fn empty_and_single_line_files_are_handled() {
        assert!(split_lines(b"").unwrap().is_empty());
        let snapshot = take_snapshot("f.txt", b"", 1, "fence", &SnapshotPolicy::default()).unwrap();
        assert!(snapshot.lines.is_empty());
        assert!(snapshot.trailing_newline);
        let one = split_lines(b"only").unwrap();
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].terminator, Terminator::None);
    }

    #[test]
    fn invalid_utf8_is_rejected_with_offset() {
        let error = split_lines(b"ok\n\xff\xfe").unwrap_err();
        assert!(matches!(error, HashlineError::InvalidUtf8 { offset: 3 }));
    }

    #[test]
    fn identical_content_lines_share_anchors_without_growing_length() {
        let snapshot = take_snapshot(
            "f.txt",
            b"same\nsame\nsame\n",
            1,
            "fence",
            &SnapshotPolicy::default(),
        )
        .unwrap();
        assert_eq!(snapshot.anchor_len, 4);
        assert_eq!(snapshot.lines[0].anchor, snapshot.lines[1].anchor);
        // Disambiguation is by line number, which each anchor carries.
        assert_ne!(snapshot.lines[0].number, snapshot.lines[1].number);
    }

    #[test]
    fn adaptive_length_grows_under_forced_prefix_collision() {
        // Deliberately forced short-hash collision: hashes share MIN prefix.
        let hashes = vec![
            format!("{}{}", "abcd", "0".repeat(60)),
            format!("{}{}", "abce", "0".repeat(60)),
        ];
        assert_eq!(adaptive_anchor_len(&hashes), 4);
        let colliding = vec![
            format!("{}{}", "abcdef", "0".repeat(58)),
            format!("{}{}", "abcd11", "1".repeat(58)),
        ];
        assert_eq!(adaptive_anchor_len(&colliding), 6);
    }

    #[test]
    fn size_bounds_fail_closed() {
        let policy = SnapshotPolicy {
            max_bytes: 4,
            max_lines: 100,
        };
        assert!(matches!(
            take_snapshot("f.txt", b"12345", 1, "fence", &policy),
            Err(HashlineError::TooLarge { .. })
        ));
        let policy = SnapshotPolicy {
            max_bytes: 1024,
            max_lines: 2,
        };
        assert!(matches!(
            take_snapshot("f.txt", b"a\nb\nc\n", 1, "fence", &policy),
            Err(HashlineError::TooLarge { .. })
        ));
    }

    #[test]
    fn digest_is_domain_separated_and_content_bound() {
        let a = take_snapshot("f.txt", b"x\n", 1, "fence", &SnapshotPolicy::default()).unwrap();
        let b = take_snapshot("f.txt", b"y\n", 1, "fence", &SnapshotPolicy::default()).unwrap();
        assert_ne!(a.file_digest, b.file_digest);
        // Domain separation: the digest is not the plain sha256 of contents.
        use sha2::{Digest, Sha256};
        let plain = format!("{:x}", Sha256::digest(b"x\n"));
        assert_ne!(a.file_digest, plain);
    }
}
