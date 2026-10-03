//! Read-only discovery of portable skills from operator-configured roots.
//!
//! This is an import source, never a second runtime registry: selecting or
//! reading a document does not create, trust, or promote a company skill.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path as FsPath, PathBuf};

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::console::ConsoleState;
use crate::skill_markdown::{SkillMdCatalog, collect_skill_roots, enumerate_skill_md_under_root};

const SCHEMA: &str = "hsm.company_skill_library.v1";
const MAX_DOCUMENT_BYTES: usize = 128 * 1024;
const MAX_LIBRARY_BYTES: usize = 32 * 1024 * 1024;
const MAX_LIBRARY_ENTRIES: usize = 1000;

type ApiResult = Result<Json<Value>, (StatusCode, Json<Value>)>;

#[derive(Clone, Debug, Serialize)]
pub(crate) struct SkillLibrarySummary {
    pub slug: String,
    pub name: String,
    pub description: String,
    /// SHA-256 of the exact UTF-8 `body` returned by the entry endpoint.
    pub content_sha256: String,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct SkillLibraryEntry {
    #[serde(flatten)]
    pub summary: SkillLibrarySummary,
    pub body: String,
}

#[derive(Default)]
pub(crate) struct SkillLibrary {
    pub entries: BTreeMap<String, SkillLibraryEntry>,
    pub truncated: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EntryQuery {
    slug: String,
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/skills/library",
            get(list_library),
        )
        .route(
            "/api/company/companies/:company_id/skills/library/entry",
            get(get_library_entry),
        )
}

fn approved_roots(home: &FsPath) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    // These are fixed skill locations relative to the server-owned home, not
    // request parameters. External directories must be configured by the host.
    if let Ok(home) = home.canonicalize() {
        for relative in ["skills", ".agents/skills", ".claude/skills"] {
            if open_without_symlinks(&home, FsPath::new(relative))
                .and_then(|file| file.metadata())
                .is_ok_and(|metadata| metadata.is_dir())
            {
                roots.push(home.join(relative));
            }
        }
    }
    // `collect_skill_roots` prepends home/skills; the fixed roots above already
    // validated that branch without following an intermediate symlink.
    roots.extend(collect_skill_roots(home).into_iter().skip(1));
    roots
}

async fn load_library(
    st: &ConsoleState,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<SkillLibrary, (StatusCode, Json<Value>)> {
    let pool = st.company_db.as_ref().ok_or_else(super::no_db)?;
    super::http_ops::require_company_read_principal(pool, company_id, headers).await?;
    let roots = approved_roots(&st.home);
    tokio::task::spawn_blocking(move || SkillLibrary::discover(&roots))
        .await
        .map_err(|_| library_unavailable())?
        .map_err(|_| library_unavailable())
}

fn library_unavailable() -> (StatusCode, Json<Value>) {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({ "error": "portable skill library is unavailable" })),
    )
}

async fn list_library(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> ApiResult {
    let library = load_library(&st, company_id, &headers).await?;
    let skills: Vec<_> = library
        .entries
        .values()
        .map(|entry| &entry.summary)
        .collect();
    Ok(Json(json!({
        "schema": SCHEMA,
        "agent_builder_contract": "hsm.agent_builder.v1",
        "company_id": company_id,
        "total": skills.len(),
        "truncated": library.truncated,
        "skills": skills,
    })))
}

async fn get_library_entry(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Query(query): Query<EntryQuery>,
) -> ApiResult {
    if !valid_slug(&query.slug) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid portable skill slug" })),
        ));
    }
    let mut library = load_library(&st, company_id, &headers).await?;
    let entry = library.entries.remove(&query.slug).ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "portable skill is not available in the approved library" })),
        )
    })?;
    Ok(Json(json!({
        "schema": SCHEMA,
        "company_id": company_id,
        "skill": entry,
    })))
}

fn valid_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= 192
        && slug.split('/').all(|part| {
            !part.is_empty()
                && !matches!(part, "." | "..")
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        })
}

impl SkillLibrary {
    /// Project the approved filesystem library through the canonical portable
    /// catalog. Its parser reads an ephemeral, bounded snapshot, so metadata,
    /// body, and digest all describe the same document even if an operator
    /// updates the original file concurrently. Snapshot files are deleted when
    /// this function returns; no company or runtime state is written.
    pub(crate) fn discover(roots: &[PathBuf]) -> io::Result<Self> {
        let snapshot = tempfile::Builder::new()
            .prefix("hsm-skill-library-")
            .tempdir()?;
        let mut seen_roots = HashSet::new();
        let mut selected = HashSet::new();
        let mut total_bytes = 0usize;
        let mut truncated = false;
        'roots: for configured_root in roots {
            // A configured directory may be absent. Symlink roots are never
            // accepted as an implicit grant to another filesystem tree.
            if !fs::symlink_metadata(configured_root)
                .is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink())
            {
                continue;
            }
            let Ok(root) = configured_root.canonicalize() else {
                continue;
            };
            if !seen_roots.insert(root.clone()) {
                continue;
            }
            let Ok(candidates) = enumerate_skill_md_under_root(&root) else {
                continue;
            };
            for (slug, file_path) in candidates {
                if !valid_slug(&slug) || selected.contains(&slug) {
                    continue;
                }
                if selected.len() == MAX_LIBRARY_ENTRIES {
                    truncated = true;
                    break 'roots;
                }
                let Ok(relative) = file_path.strip_prefix(&root) else {
                    continue;
                };
                let Ok(raw) = read_approved_document(&root, relative) else {
                    continue;
                };
                if total_bytes.saturating_add(raw.len()) > MAX_LIBRARY_BYTES {
                    truncated = true;
                    break 'roots;
                }
                let directory = snapshot.path().join(&slug);
                fs::create_dir_all(&directory)?;
                fs::write(directory.join("SKILL.md"), &raw)?;
                total_bytes += raw.len();
                selected.insert(slug);
            }
        }
        let catalog = SkillMdCatalog::from_roots(&[snapshot.path().to_path_buf()]);
        let mut entries = BTreeMap::new();
        for slug in selected {
            let Some(summary) = catalog.get(&slug) else {
                continue;
            };
            let Ok(body) = catalog.read_body(&slug, MAX_DOCUMENT_BYTES) else {
                continue;
            };
            if body.trim().is_empty() || body.len() > MAX_DOCUMENT_BYTES {
                continue;
            }
            let content_sha256 = format!("{:x}", Sha256::digest(body.as_bytes()));
            entries.insert(
                slug.clone(),
                SkillLibraryEntry {
                    summary: SkillLibrarySummary {
                        slug,
                        name: summary.name.chars().take(160).collect(),
                        description: summary.description.chars().take(1600).collect(),
                        content_sha256,
                    },
                    body,
                },
            );
        }
        Ok(Self { entries, truncated })
    }
}

fn read_approved_document(root: &FsPath, relative: &FsPath) -> io::Result<String> {
    let mut file = open_without_symlinks(root, relative)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > MAX_DOCUMENT_BYTES as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "skill document exceeds the library limit",
        ));
    }
    let mut raw = String::new();
    file.by_ref()
        .take((MAX_DOCUMENT_BYTES + 1) as u64)
        .read_to_string(&mut raw)?;
    if raw.len() > MAX_DOCUMENT_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "skill document exceeds the library limit",
        ));
    }
    Ok(raw)
}

/// Resolve every component relative to an already-open approved directory.
/// `O_NOFOLLOW` on each step closes the parent-directory symlink race that a
/// canonicalize-then-read check would leave open.
#[cfg(unix)]
fn open_without_symlinks(root: &FsPath, relative: &FsPath) -> io::Result<File> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;

    let relative_components = relative.components().collect::<Vec<_>>();
    if !root.is_absolute()
        || relative_components.is_empty()
        || relative_components
            .iter()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid skill resource",
        ));
    }
    let components = root
        .components()
        .filter(|component| !matches!(component, Component::RootDir))
        .chain(relative_components)
        .collect::<Vec<_>>();
    if components
        .iter()
        .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid approved root",
        ));
    }
    let mut current = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open("/")?;
    for (index, component) in components.iter().enumerate() {
        let name = CString::new(component.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid skill resource"))?;
        let flags = libc::O_RDONLY
            | libc::O_NOFOLLOW
            | libc::O_CLOEXEC
            | libc::O_NONBLOCK
            | if index + 1 == components.len() {
                0
            } else {
                libc::O_DIRECTORY
            };
        // SAFETY: current owns a live directory fd; name is NUL-terminated;
        // the returned fd is checked and immediately transferred to File.
        let fd = unsafe { libc::openat(current.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        current = unsafe { File::from_raw_fd(fd) };
    }
    Ok(current)
}

#[cfg(not(unix))]
fn open_without_symlinks(_root: &FsPath, _relative: &FsPath) -> io::Result<File> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "portable skill library requires a no-follow filesystem reader",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_skill(root: &FsPath, slug: &str, body: &str) {
        let directory = root.join(slug);
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            directory.join("SKILL.md"),
            format!(
                "---\nname: {}\ndescription: Prepare a clear weekly update.\n---\n\n{body}",
                slug.rsplit('/').next().unwrap()
            ),
        )
        .unwrap();
    }

    #[test]
    fn library_returns_catalog_metadata_and_digest_of_exact_selected_body() {
        let root = tempfile::tempdir().unwrap();
        write_skill(
            root.path(),
            "operations/weekly-update",
            "# Weekly update\n\nSummarize confirmed changes.",
        );
        let library = SkillLibrary::discover(&[root.path().to_path_buf()]).unwrap();
        let entry = &library.entries["operations/weekly-update"];
        assert_eq!(entry.summary.name, "Weekly Update");
        assert_eq!(entry.summary.description, "Prepare a clear weekly update.");
        assert!(entry.body.contains("Summarize confirmed changes."));
        assert!(!entry.body.contains("description:"));
        assert_eq!(
            entry.summary.content_sha256,
            format!("{:x}", Sha256::digest(entry.body.as_bytes()))
        );
        let public = serde_json::to_string(entry).unwrap();
        assert!(
            !public.contains(&root.path().to_string_lossy().to_string()),
            "a library response must not expose local paths"
        );
    }

    #[test]
    fn library_excludes_oversized_documents_and_keeps_first_approved_root() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        write_skill(first.path(), "weekly-update", "First approved version.");
        write_skill(second.path(), "weekly-update", "Later conflicting version.");
        write_skill(
            first.path(),
            "too-large",
            &"x".repeat(MAX_DOCUMENT_BYTES + 1),
        );
        let library =
            SkillLibrary::discover(&[first.path().to_path_buf(), second.path().to_path_buf()])
                .unwrap();
        assert_eq!(library.entries.len(), 1);
        assert!(
            library.entries["weekly-update"]
                .body
                .contains("First approved version.")
        );
    }

    #[cfg(unix)]
    #[test]
    fn library_never_selects_symlinked_roots_directories_or_files() {
        use std::os::unix::fs::symlink;
        let approved = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        write_skill(outside.path(), "private", "Not approved for this library.");
        symlink(outside.path(), approved.path().join("linked-root")).unwrap();
        symlink(
            outside.path().join("private"),
            approved.path().join("linked-directory"),
        )
        .unwrap();
        fs::create_dir(approved.path().join("linked-file")).unwrap();
        symlink(
            outside.path().join("private/SKILL.md"),
            approved.path().join("linked-file/SKILL.md"),
        )
        .unwrap();
        let library = SkillLibrary::discover(&[
            approved.path().to_path_buf(),
            approved.path().join("linked-root"),
        ])
        .unwrap();
        assert!(
            library.entries.is_empty(),
            "outside documents must not appear through any symlink"
        );
        assert!(
            read_approved_document(approved.path(), FsPath::new("linked-directory/SKILL.md"))
                .is_err(),
            "the selected-file reader must reject a parent swapped to a symlink too"
        );
    }

    #[test]
    fn entry_query_accepts_only_an_opaque_portable_slug() {
        for slug in [
            "../private",
            "/private",
            "ok/../private",
            "ok//private",
            "ok\\private",
        ] {
            assert!(!valid_slug(slug), "invalid slug must not resolve: {slug}");
        }
        assert!(valid_slug("hermes-main/research/weekly-update"));
        assert!(
            serde_json::from_value::<EntryQuery>(json!({"slug":"weekly-update","path":"/private"}))
                .is_err()
        );
    }
}
