//! Which company a principal-bearing company read addresses.
//!
//! Pure request classification, kept free of axum and sqlx so the decision
//! table is testable on its own. [`super::require_presented_principal`] owns
//! the database half.

use uuid::Uuid;

/// What the presented-principal gate must do with one request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReadScope {
    /// No principal token, not a read, or not a Company OS path: the gate
    /// does nothing.
    Unchecked,
    /// Authenticate the token for this company.
    Company(Uuid),
    /// Look up the task's company, require it to match `claimed` when the
    /// caller named one, then authenticate the token for it.
    Task {
        task_id: Uuid,
        claimed: Option<Uuid>,
    },
    /// Refuse before any database work.
    Refuse(Refusal),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The path, `x-hsm-principal-company-id`, and `company_id` query
    /// parameter do not all name the same company.
    CompanyMismatch,
    /// A principal token was presented but the request names no company the
    /// token could be authenticated against, or names one malformed.
    CompanyUnbound,
    /// `GET /api/company/companies` without a bound company would list every
    /// tenant. A company principal must name its company; the handler then
    /// lists only that company.
    TenantListing,
}

impl Refusal {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Refusal::CompanyMismatch => "principal_company_mismatch",
            Refusal::CompanyUnbound => "principal_company_unbound",
            Refusal::TenantListing => "principal_tenant_listing_refused",
        }
    }
}

const COMPANY_API_PREFIX: &str = "/api/company/";

/// Classify a request for the presented-principal gate.
///
/// * `is_read` — GET or HEAD. Mutations are authenticated by mutation
///   admission and are left alone here.
/// * `token_presented` — a non-empty `x-hsm-principal-token` header.
/// * `header_company` — the raw `x-hsm-principal-company-id` value, if sent.
pub(crate) fn classify(
    is_read: bool,
    path: &str,
    query: Option<&str>,
    token_presented: bool,
    header_company: Option<&str>,
) -> ReadScope {
    if !token_presented || !is_read {
        return ReadScope::Unchecked;
    }
    let Some(rest) = path.strip_prefix(COMPANY_API_PREFIX) else {
        return ReadScope::Unchecked;
    };
    let header = match header_company.map(str::trim) {
        None => None,
        Some(raw) => match parse_company(raw) {
            Some(id) => Some(id),
            None => return ReadScope::Refuse(Refusal::CompanyUnbound),
        },
    };
    let query_company = match query.and_then(query_company_id) {
        None => None,
        Some(raw) => match parse_company(raw) {
            Some(id) => Some(id),
            None => return ReadScope::Refuse(Refusal::CompanyUnbound),
        },
    };
    let mut segments = rest.split('/');
    let first = segments.next().unwrap_or("");
    let second = segments.next().filter(|segment| !segment.is_empty());

    if first == "companies" {
        let Some(second) = second else {
            // The list handler answers a bound principal with its own company
            // only, so the token is authenticated for the company it names.
            return match (header, query_company) {
                (Some(h), Some(q)) if h != q => ReadScope::Refuse(Refusal::CompanyMismatch),
                (Some(company), _) => ReadScope::Company(company),
                _ => ReadScope::Refuse(Refusal::TenantListing),
            };
        };
        let Some(path_company) = parse_company(second) else {
            return ReadScope::Refuse(Refusal::CompanyUnbound);
        };
        return match agree(&[Some(path_company), header, query_company]) {
            Some(company) => ReadScope::Company(company),
            None => ReadScope::Refuse(Refusal::CompanyMismatch),
        };
    }
    if first == "tasks" {
        if let Some(task_id) = second.and_then(parse_company) {
            return match (header, query_company) {
                (Some(h), Some(q)) if h != q => ReadScope::Refuse(Refusal::CompanyMismatch),
                (claimed, other) => ReadScope::Task {
                    task_id,
                    claimed: claimed.or(other),
                },
            };
        }
    }
    match (header, query_company) {
        (None, None) => ReadScope::Refuse(Refusal::CompanyUnbound),
        (Some(h), Some(q)) if h != q => ReadScope::Refuse(Refusal::CompanyMismatch),
        (Some(company), _) | (None, Some(company)) => ReadScope::Company(company),
    }
}

/// The one company every named source agrees on. `None` when two differ.
/// Callers always pass at least one `Some`.
fn agree(candidates: &[Option<Uuid>]) -> Option<Uuid> {
    let mut named = candidates.iter().flatten();
    let first = *named.next()?;
    named.all(|other| *other == first).then_some(first)
}

fn parse_company(raw: &str) -> Option<Uuid> {
    // Hyphenated form only: the gate must not accept spellings that a handler's
    // `Path<Uuid>` extractor would read differently from a string comparison.
    if raw.len() != 36 {
        return None;
    }
    Uuid::parse_str(raw).ok()
}

/// The `company_id` query parameter, undecoded. A percent-encoded UUID fails
/// [`parse_company`] and is refused rather than guessed at.
fn query_company_id(query: &str) -> Option<&str> {
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(key, _)| *key == "company_id")
        .map(|(_, value)| value)
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    const B: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    const T: &str = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";

    fn id(raw: &str) -> Uuid {
        Uuid::parse_str(raw).unwrap()
    }

    fn read(path: &str, query: Option<&str>, header: Option<&str>) -> ReadScope {
        classify(true, path, query, true, header)
    }

    #[test]
    fn requests_without_a_principal_token_are_untouched() {
        assert_eq!(
            classify(true, "/api/company/companies", None, false, None),
            ReadScope::Unchecked,
            "host-transport callers hold the bearer itself and keep today's behaviour"
        );
    }

    #[test]
    fn mutations_are_left_to_mutation_admission() {
        assert_eq!(
            classify(false, "/api/company/companies/x/tasks", None, true, None),
            ReadScope::Unchecked
        );
    }

    #[test]
    fn paths_outside_the_company_api_are_untouched() {
        assert_eq!(read("/api/console/thing", None, None), ReadScope::Unchecked);
    }

    #[test]
    fn a_principal_never_receives_the_tenant_listing() {
        assert_eq!(
            read("/api/company/companies", None, None),
            ReadScope::Refuse(Refusal::TenantListing)
        );
        assert_eq!(
            read(
                "/api/company/companies/",
                Some(&format!("company_id={A}")),
                None
            ),
            ReadScope::Refuse(Refusal::TenantListing),
            "a query company alone does not bind the listing"
        );
    }

    #[test]
    fn a_bound_principal_lists_only_its_own_company() {
        assert_eq!(
            read("/api/company/companies", None, Some(A)),
            ReadScope::Company(id(A))
        );
        assert_eq!(
            read("/api/company/companies/", None, Some(A)),
            ReadScope::Company(id(A))
        );
        assert_eq!(
            read(
                "/api/company/companies",
                Some(&format!("company_id={B}")),
                Some(A)
            ),
            ReadScope::Refuse(Refusal::CompanyMismatch)
        );
    }

    #[test]
    fn a_company_path_binds_the_token_to_that_company() {
        assert_eq!(
            read(&format!("/api/company/companies/{A}/memory"), None, None),
            ReadScope::Company(id(A))
        );
        assert_eq!(
            read(&format!("/api/company/companies/{A}"), None, Some(A)),
            ReadScope::Company(id(A))
        );
    }

    #[test]
    fn a_header_naming_another_company_is_a_mismatch() {
        assert_eq!(
            read(&format!("/api/company/companies/{B}/memory"), None, Some(A)),
            ReadScope::Refuse(Refusal::CompanyMismatch)
        );
    }

    #[test]
    fn a_query_company_naming_another_company_is_a_mismatch() {
        assert_eq!(
            read(
                &format!("/api/company/companies/{A}/x"),
                Some(&format!("limit=5&company_id={B}")),
                None
            ),
            ReadScope::Refuse(Refusal::CompanyMismatch)
        );
        assert_eq!(
            read(
                "/api/company/hitl/preferences",
                Some(&format!("company_id={B}")),
                Some(A)
            ),
            ReadScope::Refuse(Refusal::CompanyMismatch)
        );
    }

    #[test]
    fn a_non_uuid_company_segment_is_refused_not_skipped() {
        assert_eq!(
            read("/api/company/companies/acme/memory", None, Some(A)),
            ReadScope::Refuse(Refusal::CompanyUnbound)
        );
        assert_eq!(
            read(
                &format!("/api/company/companies/{}/x", A.replace('-', "")),
                None,
                None
            ),
            ReadScope::Refuse(Refusal::CompanyUnbound),
            "simple-form UUIDs are refused so the gate and the extractor cannot disagree"
        );
    }

    #[test]
    fn a_malformed_header_or_query_company_is_refused() {
        assert_eq!(
            read(
                &format!("/api/company/companies/{A}"),
                None,
                Some("not-a-uuid")
            ),
            ReadScope::Refuse(Refusal::CompanyUnbound)
        );
        assert_eq!(
            read(
                "/api/company/hitl/preferences",
                Some("company_id=%61aaa"),
                Some(A)
            ),
            ReadScope::Refuse(Refusal::CompanyUnbound)
        );
    }

    #[test]
    fn task_reads_resolve_the_company_from_the_task() {
        assert_eq!(
            read(&format!("/api/company/tasks/{T}/context"), None, Some(A)),
            ReadScope::Task {
                task_id: id(T),
                claimed: Some(id(A))
            }
        );
        assert_eq!(
            read(&format!("/api/company/tasks/{T}/context"), None, None),
            ReadScope::Task {
                task_id: id(T),
                claimed: None
            }
        );
    }

    #[test]
    fn global_reads_bind_to_the_named_company() {
        assert_eq!(
            read("/api/company/operator-vocabulary", None, Some(A)),
            ReadScope::Company(id(A))
        );
        assert_eq!(
            read(
                "/api/company/hitl/preferences",
                Some(&format!("company_id={A}")),
                None
            ),
            ReadScope::Company(id(A))
        );
    }

    #[test]
    fn a_global_read_that_names_no_company_is_refused() {
        assert_eq!(
            read("/api/company/operator-vocabulary", None, None),
            ReadScope::Refuse(Refusal::CompanyUnbound)
        );
    }
}
