//! The SCOPE_ANY guard's single tenant exception: an owner or admin erasing
//! their own company. PATCH of the company root can repoint `hsmii_home` (a
//! server filesystem root), so it must stay platform-only.

use axum::http::Method;
use uuid::Uuid;

use super::{company_root_erasure_admission, CompanyRootErasure};

fn company() -> Uuid {
    Uuid::parse_str("11111111-1111-1111-1111-111111111111").unwrap()
}

fn root(id: Uuid) -> String {
    format!("/api/company/companies/{id}")
}

#[test]
fn owner_or_admin_may_delete_their_own_company() {
    assert_eq!(
        company_root_erasure_admission(&Method::DELETE, &root(company()), company(), true),
        CompanyRootErasure::Admitted
    );
}

#[test]
fn other_tenant_principals_get_the_handler_refusal_code_on_delete() {
    assert_eq!(
        company_root_erasure_admission(&Method::DELETE, &root(company()), company(), false),
        CompanyRootErasure::OwnerOrAdminRequired
    );
}

#[test]
fn owner_cannot_patch_or_put_the_company_root() {
    for method in [Method::PATCH, Method::PUT, Method::POST] {
        assert_eq!(
            company_root_erasure_admission(&method, &root(company()), company(), true),
            CompanyRootErasure::NotCompanyRootErasure,
            "{method} on the company root must stay platform-only"
        );
    }
}

#[test]
fn owner_cannot_delete_another_company_or_a_global_route() {
    let other = Uuid::parse_str("22222222-2222-2222-2222-222222222222").unwrap();
    for path in [
        root(other),
        format!("{}/tasks", root(company())),
        "/api/company/companies".to_string(),
        "/api/company/passports/x".to_string(),
        format!("{}/", root(company())),
    ] {
        assert_eq!(
            company_root_erasure_admission(&Method::DELETE, &path, company(), true),
            CompanyRootErasure::NotCompanyRootErasure,
            "DELETE {path} must stay platform-only"
        );
    }
}
