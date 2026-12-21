//! GraphQL lowers into the same authenticated, reviewed and certified compiler path.
use super::property_fixture::*;
use super::*;

const PROPERTY_DOCUMENT: &str = "query PropertyCase($input: PropertyEvidenceInput!) { propertyEvidence(input: $input) { answer } }";
const ORDERS_DOCUMENT: &str = "query OrdersCase($input: RecordedOrdersInput!) { recordedOrders(input: $input) { measurements } }";

pub(super) fn property_envelope(mut typed_query: Value) -> Value {
    typed_query.as_object_mut().unwrap().remove("model");
    json!({"language":"graphql","document":PROPERTY_DOCUMENT,
        "operation_name":"PropertyCase","variables":{"input":typed_query}})
}

fn orders_envelope(query: Value) -> Value {
    json!({"language":"graphql","document":ORDERS_DOCUMENT,
        "operation_name":"OrdersCase","variables":{"input":query}})
}

fn synthetic_cases() -> Value {
    json!({"property_evidence":synthetic_evidence(),"cases":[
        {"case_key":"selected-invoices","query":selected_question(),"expected_rows":selected_gold()},
        {"case_key":"paid-invoice","query":paid_question(),"expected_rows":paid_gold()},
        {"case_key":"missing-annex","query":missing_annex_question(),"refusal":{"status":400,"code":"heating_annex_evidence_missing"}},
        {"case_key":"dated-intercom","query":intercom_question("2026-05-31"),"expected_rows":intercom_gold(true)},
        {"case_key":"incident-associations","query":incidents_question(),"expected_rows":incidents_gold()}
    ]})
}

async fn run_cases(input: Value, fixture_kind: &str) {
    let p = PropertyFixture::new(input["property_evidence"].clone()).await;
    let cases = input["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 5, "all five property questions must execute");
    for case in cases {
        let mut typed = if case["query"].get("model").is_some() {
            case["query"].clone()
        } else {
            p.query(case["query"].clone())
        };
        typed["snapshot_id"] = json!(p.snapshot);
        let graphql = property_envelope(typed);
        if let Some(refusal) = case.get("refusal") {
            let (status, body) = p
                .refuse_compile(
                    graphql,
                    StatusCode::from_u16(
                        u16::try_from(refusal["status"].as_u64().unwrap()).unwrap(),
                    )
                    .unwrap(),
                    refusal["code"].as_str().unwrap(),
                )
                .await;
            println!(
                "\nHSM_PROPERTY_GRAPHQL_HTTP_CASE {}",
                json!({"fixture_kind":fixture_kind,
                "authority":"owned_synthetic_fixture","case_key":case["case_key"],
                "status":status.as_u16(),"code":body["code"],"body":body})
            );
        } else {
            let gold = &case["expected_rows"];
            let compiled = p.compile(graphql).await;
            let certificate = p.certify(&compiled, gold.clone()).await;
            let (status, body) = p.assert_answer(&compiled, certificate, gold).await;
            println!(
                "\nHSM_PROPERTY_GRAPHQL_HTTP_CASE {}",
                json!({"fixture_kind":fixture_kind,
                "authority":"owned_synthetic_fixture","case_key":case["case_key"],
                "status":status.as_u16(),"body":body,
                "query_key":compiled["candidate"]["query_definition"]["query_key"],
                "model_digest":compiled["candidate"]["model_digest"],"certificate_id":certificate})
            );
        }
    }
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn graphql_and_typed_inputs_share_candidates_and_certified_execution() {
    let f = Fixture::new().await;
    let typed = f.compile(f.query.clone()).await;
    let graphql = f.compile(orders_envelope(f.query.clone())).await;
    for field in ["definition_id", "version_id", "candidate"] {
        assert_eq!(
            typed[field], graphql[field],
            "orders identity differs at {field}"
        );
    }
    f.approve(&graphql).await;
    let (status, body) = f.execute(&graphql, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["rows"][0]["value"], "5");
    f.assert_execution_receipt(&body, "validated").await;

    let p = PropertyFixture::new(synthetic_evidence()).await;
    let query = p.query(selected_question());
    let typed = p.compile(query.clone()).await;
    let graphql = p.compile(property_envelope(query)).await;
    for field in ["definition_id", "version_id", "candidate"] {
        assert_eq!(
            typed[field], graphql[field],
            "property identity differs at {field}"
        );
    }
    let gold = selected_gold();
    let certificate = p.certify(&graphql, gold.clone()).await;
    p.assert_answer(&graphql, certificate, &gold).await;
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn graphql_synthetic_five_questions_match_independent_gold_and_refusals() {
    run_cases(synthetic_cases(), "synthetic").await;
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn graphql_private_or_synthetic_five_questions_match_independent_gold_and_refusals() {
    let input = PropertyFixture::private_or_synthetic_input(synthetic_cases()).await;
    let kind = if std::env::var_os("HSM_ENTICY_PROPERTY_FIXTURE").is_some() {
        "private_manifest"
    } else {
        "synthetic_fallback"
    };
    run_cases(input, kind).await;
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn graphql_auth_scope_and_unsupported_syntax_refuse_with_receipts() {
    let p = PropertyFixture::new(synthetic_evidence()).await;
    let f = &p.authority;
    let valid = property_envelope(p.query(selected_question()));
    let before = f.refusals().await;
    let (status, body) = f
        .request(
            &f.path("compile"),
            None,
            json!({"source_id":f.source,"query":valid}),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    f.assert_refusal_receipt(before, None).await;
    let before = f.refusals().await;
    let (status, body) = f
        .request(
            &f.path("compile"),
            Some(&f.worker),
            json!({"source_id":f.foreign_source,"query":valid}),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    f.assert_refusal_receipt(before, Some("business_source_not_found"))
        .await;
    let before = f.refusals().await;
    let (status, body) = f
        .request(
            &f.path("compile"),
            Some(&f.worker),
            json!({"source_id":f.source,"query":valid,"context":{"company_id":f.foreign_company}}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    f.assert_refusal_receipt(before, Some("invalid_compile_request"))
        .await;
    let foreign = PropertyFixture::new(synthetic_evidence()).await;
    let mut wrong_snapshot = valid.clone();
    wrong_snapshot["variables"]["input"]["snapshot_id"] = json!(foreign.snapshot);
    p.refuse_compile(
        wrong_snapshot,
        StatusCode::CONFLICT,
        "source_snapshot_mismatch",
    )
    .await;
    let mut wrong_building = valid.clone();
    wrong_building["variables"]["input"]["building_key"] = json!("synthetic-foreign-building");
    p.refuse_compile(
        wrong_building,
        StatusCode::BAD_REQUEST,
        "building_not_established",
    )
    .await;

    for (case, code) in [
        ("parse_error", "graphql_parse_error"),
        ("alias", "graphql_selection_not_supported"),
        ("fragment", "graphql_operation_not_supported"),
        ("directive", "graphql_selection_not_supported"),
        ("unknown_root", "graphql_root_not_supported"),
        ("duplicate_selection", "graphql_selection_not_supported"),
        ("unused_variable", "graphql_variable_error"),
        ("mistyped_variable", "graphql_variable_error"),
        ("missing_variable", "graphql_variable_error"),
        ("operation_name", "graphql_operation_name_mismatch"),
        ("mutation", "graphql_operation_not_supported"),
        ("authority_input", "graphql_variable_error"),
        ("authority_envelope", "invalid_graphql_request"),
        ("raw_sql_input", "graphql_variable_error"),
        ("raw_sql_envelope", "invalid_graphql_request"),
        ("bad_language", "invalid_graphql_request"),
    ] {
        let mut query = valid.clone();
        match case {
            "parse_error" => query["document"] = json!("query PropertyCase {"),
            "alias" => query["document"] = json!("query PropertyCase($input: PropertyEvidenceInput!) { aliased: propertyEvidence(input:$input) { answer } }"),
            "fragment" => query["document"] = json!("query PropertyCase($input: PropertyEvidenceInput!) { propertyEvidence(input:$input) { ...AnswerFields } } fragment AnswerFields on PropertyEvidenceResult { answer }"),
            "directive" => query["document"] = json!("query PropertyCase($input: PropertyEvidenceInput!) { propertyEvidence(input:$input) @skip(if:true) { answer } }"),
            "unknown_root" => query["document"] = json!("query PropertyCase($input: PropertyEvidenceInput!) { otherEvidence(input:$input) { answer } }"),
            "duplicate_selection" => query["document"] = json!("query PropertyCase($input: PropertyEvidenceInput!) { propertyEvidence(input:$input) { answer answer } }"),
            "unused_variable" => { query["document"] = json!("query PropertyCase($input: PropertyEvidenceInput!, $unused: String) { propertyEvidence(input:$input) { answer } }"); query["variables"]["unused"] = json!("unused"); },
            "mistyped_variable" => query["document"] = json!("query PropertyCase($input: String!) { propertyEvidence(input:$input) { answer } }"),
            "missing_variable" => query["variables"] = json!({}),
            "operation_name" => query["operation_name"] = json!("OtherOperation"),
            "mutation" => query["document"] = json!("mutation PropertyCase($input: PropertyEvidenceInput!) { propertyEvidence(input:$input) { answer } }"),
            "authority_input" => query["variables"]["input"]["company_id"] = json!(f.foreign_company),
            "authority_envelope" => query["context"] = json!({"company_id":f.foreign_company}),
            "raw_sql_input" => query["variables"]["input"]["sql_text"] = json!("SELECT 1"),
            "raw_sql_envelope" => query["sql_text"] = json!("SELECT 1"),
            "bad_language" => query["language"] = json!("unrecognized"),
            _ => unreachable!(),
        }
        p.refuse_compile(query, StatusCode::BAD_REQUEST, code).await;
    }
    for (question, code) in [
        (
            json!({"kind":"current_pending_count"}),
            "current_pending_count_not_established",
        ),
        (
            json!({"kind":"current_open_claim_count"}),
            "current_open_claim_count_not_established",
        ),
        (
            json!({"kind":"payment_action","invoice":paid_question()["invoice"]}),
            "payment_action_forbidden",
        ),
    ] {
        p.refuse_compile(
            property_envelope(p.query(question)),
            StatusCode::BAD_REQUEST,
            code,
        )
        .await;
    }
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn graphql_still_requires_meaning_certificate_policy_and_full_execution_limit() {
    let p = PropertyFixture::new(synthetic_evidence()).await;
    let compiled = p
        .compile(property_envelope(p.query(selected_question())))
        .await;
    let f = &p.authority;
    let before = f.refusals().await;
    let (status, body) = p.execute(&compiled, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    f.assert_refusal_receipt(before, Some("approved_query_not_found"))
        .await;
    f.meaning_approve(&compiled).await;
    let before = f.refusals().await;
    let (status, body) = p.execute(&compiled, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    f.assert_refusal_receipt(before, Some("query_certification_required"))
        .await;
    let gold = selected_gold();
    let evidence = p
        .reconciliation(&compiled, gold.clone(), gold.clone(), p.snapshot)
        .await;
    let certificate = f.certify_evidence(&compiled, &evidence).await;
    let mut lower_limit = PropertyFixture::execution_body(&compiled, Some(certificate));
    lower_limit["limit"] = json!(100);
    let before = f.refusals().await;
    let (status, body) = f
        .request(&f.path("query"), Some(&f.worker), lower_limit)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    f.assert_refusal_receipt(before, Some("compiler_execution_limit_required"))
        .await;
    f.policy("invoice", "external_report", "deny").await;
    let before = f.refusals().await;
    let (status, body) = p.execute(&compiled, Some(certificate)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    f.assert_refusal_receipt(before, Some("business_data_policy_denied"))
        .await;
    f.policy("invoice", "external_report", "allow").await;
    p.assert_answer(&compiled, certificate, &gold).await;
}
