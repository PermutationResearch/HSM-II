//! Exact route classification for compiler authoring and human-only certificates.

use super::{
    handler_owns_admission, human_approval_mutation_path, member_may_decide, mutation_scope,
    HUMAN_APPROVAL_SCOPE, SCOPE_TOOLS,
};

#[test]
fn analytics_certification_writes_require_the_exact_human_lane() {
    let base = "/api/company/companies/11111111-1111-1111-1111-111111111111/governed-analytics";
    for suffix in [
        "queries/orders.v3/versions/1/review",
        "certifications",
        "certifications/22222222-2222-2222-2222-222222222222/deprecate",
    ] {
        let path = format!("{base}/{suffix}");
        assert_eq!(mutation_scope(&path), HUMAN_APPROVAL_SCOPE, "{path}");
        assert!(human_approval_mutation_path(&path), "{path}");
        assert!(
            !member_may_decide(&path),
            "{path} requires an owner/admin human"
        );
        assert!(handler_owns_admission("POST", &path), "{path}");
        assert!(!handler_owns_admission("GET", &path), "{path}");
    }
    for suffix in [
        "certifications/extra",
        "certifications/22222222-2222-2222-2222-222222222222/deprecate/extra",
        "queries/orders.v3/versions/1/review/extra",
    ] {
        let path = format!("{base}/{suffix}");
        assert!(!human_approval_mutation_path(&path), "decoy {path}");
    }
}

#[test]
fn analytics_compilation_and_execution_keep_the_tools_scope() {
    let base = "/api/company/companies/11111111-1111-1111-1111-111111111111/governed-analytics";
    for suffix in ["compile", "query"] {
        let path = format!("{base}/{suffix}");
        assert_eq!(mutation_scope(&path), SCOPE_TOOLS, "{path}");
        assert!(!human_approval_mutation_path(&path), "{path}");
        assert!(handler_owns_admission("POST", &path), "{path}");
    }
}
