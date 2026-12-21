use company_os_governed_compiler::{property::*, EXECUTION_CONTRACT_KEY};
use serde_json::{json, Value};
use uuid::Uuid;

fn citation(id: &str) -> Value {
    json!({"document_id":id,"digest":format!("sha256:{}","a".repeat(64)),"locator":"page 1","observed_on":"2026-01-02"})
}
fn evidence() -> PropertyEvidence {
    let documents:Vec<_> = [("invoice-doc","invoice"),("payment-doc","payment_acknowledgment"),("intercom-doc","intercom_message"),("broker-doc","broker_message"),("claim-doc","insurer_message"),("annex-doc","heating_annex")].into_iter().map(|(id,kind)|json!({"document_id":id,"building_key":"building-sample","digest":format!("sha256:{}","a".repeat(64)),"document_date":"2026-01-01","kind":kind})).collect();
    serde_json::from_value(json!({"model":MODEL_VERSION,"documents":documents,
        "invoice_revisions":[{"observation_id":"invoice-observation","building_key":"building-sample","invoice":{"supplier_key":"supplier-sample","invoice_number":"INV-SAMPLE"},"revision":1,"invoice_date":"2026-01-01","face_total":"10.10","currency":"CAD","citation":citation("invoice-doc")}],
        "payment_acknowledgments":[{"observation_id":"payment-observation","building_key":"building-sample","invoice":{"supplier_key":"supplier-sample","invoice_number":"INV-SAMPLE"},"acknowledged_on":"2026-01-02","reported_amount":"11.10","currency":null,"reported_method":"cash","status":"invoice_reported_paid","reported_invoice_balance":"0.00","citation":citation("payment-doc")}],
        "intercom_observations":[{"observation_id":"intercom-observation","building_key":"building-sample","unit":"unit-a","status":"reported_completed","channel":"email","aspect":"management_registration","requested_count":null,"citation":citation("intercom-doc")}],
        "incident_associations":[{"observation_id":"incident-observation","building_key":"building-sample","unit":"unit-a","broker_incident":{"broker_key":"broker-sample","incident_reference":"INC-SAMPLE"},"citation":citation("broker-doc")}],
        "insurer_claims":[{"observation_id":"claim-observation","building_key":"building-sample","claim":{"insurer_key":"insurer-sample","claim_number":"CLAIM-SAMPLE"},"units":["unit-a"],"broker_incident":null,"lifecycle":"unknown","event_date":"2026-01-01","citation":citation("claim-doc")}]
    })).expect("synthetic typed source")
}
fn request(question: Value) -> PropertyCompileRequest {
    serde_json::from_value(json!({"context":{"company_id":Uuid::from_u128(1),"source_id":Uuid::from_u128(2)},"query":{"model":MODEL_VERSION,"snapshot_id":Uuid::from_u128(3),"building_key":"building-sample","question":question}})).expect("closed synthetic question")
}
fn invoice_question() -> Value {
    json!({"kind":"invoice_payment_review","invoice":{"supplier_key":"supplier-sample","invoice_number":"INV-SAMPLE"}})
}
fn answer() -> Value {
    json!({"answer":{"kind":"invoice_payment_review","building_key":"building-sample","invoice_revisions":[],"payment_acknowledgments":[],"intercom_observations":[],"incident_associations":[],"insurer_claims":[],"broker_statements":[],"heating_annexes":[],"currency_totals":[],"payment_comparisons":[],"matched_unit_count":null,"broker_incident_reference_count":null,"insurer_claim_reference_count":null,"annex_distinct_unit_count":null,"refusals":[]},"as_of":"runtime-only"})
}

#[test]
fn property_candidate_pins_actual_source_and_the_whole_question() {
    let req = request(invoice_question());
    let src = evidence();
    let draft = compile(&req, &src).expect("source-backed draft");
    assert_eq!(draft.status, "draft");
    assert_eq!(draft.query_definition.ontology_version, MODEL_VERSION);
    let contract = compiled_contract(&draft.query_definition.validation_policy)
        .expect("current property contract");
    assert_eq!(contract.request, req);
    assert!(contract.query_instance_certification_required);
    assert!(
        company_os_governed_compiler::compiled_contract(&draft.query_definition.validation_policy)
            .is_err(),
        "recorded-orders parser stays separate"
    );
    for name in [
        "company_id",
        "source_id",
        "snapshot_id",
        "building_key",
        "question_json",
    ] {
        assert_eq!(
            draft.query_definition.parameter_schema["properties"][name]["enum"],
            json!([draft.parameters[name]])
        );
    }
    let mut changed = src.clone();
    changed.invoice_revisions[0].face_total = "10.11".into();
    let other = compile(&req, &changed).expect("different asserted source");
    assert_ne!(
        draft.query_definition.query_key, other.query_definition.query_key,
        "evidence content belongs to immutable identity"
    );
    let mut policy = draft.query_definition.validation_policy;
    policy[EXECUTION_CONTRACT_KEY]["evidence_digest"] = json!("forged");
    assert_eq!(
        compiled_contract(&policy)
            .expect_err("bad source pin")
            .code(),
        "invalid_compiled_contract"
    );
}

#[test]
fn property_vocabulary_and_authority_are_closed() {
    let req = request(invoice_question());
    let mut raw = serde_json::to_value(req).expect("request serializes");
    raw["query"]["sql"] = json!("SELECT 1");
    assert!(serde_json::from_value::<PropertyCompileRequest>(raw).is_err());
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
            json!({"kind":"payment_action","invoice":{"supplier_key":"supplier-sample","invoice_number":"INV-SAMPLE"}}),
            "payment_action_forbidden",
        ),
    ] {
        assert_eq!(
            compile(&request(question), &evidence())
                .expect_err("closed refusal, not source inference")
                .code(),
            code
        );
    }
    assert_eq!(query_schema()["additionalProperties"], false);
}

#[test]
fn property_annex_missing_refuses_even_without_an_invented_unit_list() {
    let query =
        request(json!({"kind":"heating_annex_coverage","annex_key":"annex-sample","units":[]}));
    let mut src = evidence();
    assert_eq!(
        validate_evidence_for_query(&query, &src)
            .expect_err("no actual annex")
            .code(),
        "heating_annex_evidence_missing"
    );
    src.heating_annexes.push(serde_json::from_value(json!({"observation_id":"annex-observation","building_key":"building-sample","annex_key":"annex-sample","units":["unit-a","unit-b"],"citation":citation("annex-doc")})).expect("typed annex"));
    assert!(
        compile(&query, &src).is_ok(),
        "empty filter covers the actual declared annex"
    );
    let uncovered = request(
        json!({"kind":"heating_annex_coverage","annex_key":"annex-sample","units":["unit-c"]}),
    );
    assert_eq!(
        compile(&uncovered, &src)
            .expect_err("complete subset required")
            .code(),
        "requested_subset_not_established"
    );
}

#[test]
fn property_documents_dates_and_revision_relationships_are_validated_before_sql() {
    let req = request(invoice_question());
    let src = evidence();
    let mut missing = src.clone();
    missing.documents.retain(|v| v.document_id != "invoice-doc");
    assert_eq!(
        compile(&req, &missing).expect_err("document absent").code(),
        "document_not_found"
    );
    let mut cross = src.clone();
    cross.invoice_revisions[0].building_key = "other-building".into();
    assert_eq!(
        compile(&req, &cross).expect_err("building explicit").code(),
        "evidence_building_mismatch"
    );
    let mut duplicate = src.clone();
    let mut revision = duplicate.invoice_revisions[0].clone();
    revision.observation_id = "different-observation".into();
    duplicate.invoice_revisions.push(revision);
    assert_eq!(
        compile(&req, &duplicate)
            .expect_err("ambiguous revision")
            .code(),
        "ambiguous_invoice_revision"
    );
    let mut money = src.clone();
    money.invoice_revisions[0].face_total = "1e3".into();
    assert_eq!(
        compile(&req, &money)
            .expect_err("no exponent/float normalization")
            .code(),
        "invalid_property_amount"
    );
    assert_eq!(
        validate_snapshot_for_query(&req, &src, "2026-01-01T00:00:00Z")
            .expect_err("observation after capture")
            .code(),
        "property_evidence_after_snapshot"
    );
    assert!(validate_snapshot_for_query(&req, &src, "2026-01-03T00:00:00Z").is_ok());
}

#[test]
fn property_duplicate_acknowledgments_cannot_multiply_invoice_totals() {
    let req = request(invoice_question());
    let mut src = evidence();
    let mut second = src.payment_acknowledgments[0].clone();
    second.observation_id = "second-ack".into();
    src.payment_acknowledgments.push(second);
    assert_eq!(
        compile(&req, &src)
            .expect_err("repeat confirmation is not a distinct payment")
            .code(),
        "ambiguous_payment_acknowledgments"
    );
    src.payment_acknowledgments.pop();
    src.payment_acknowledgments[0].currency = Some("USD".into());
    assert_eq!(
        compile(&req, &src)
            .expect_err("known currency conflict")
            .code(),
        "currency_conflict"
    );
}

#[test]
fn property_repeated_dated_incident_evidence_is_not_a_duplicate_identity() {
    let mut src = evidence();
    let mut doc = src
        .documents
        .iter()
        .find(|v| v.document_id == "broker-doc")
        .expect("broker doc")
        .clone();
    doc.document_id = "later-broker-doc".into();
    src.documents.push(doc);
    let mut later = src.incident_associations[0].clone();
    later.observation_id = "later-incident-observation".into();
    later.citation.document_id = "later-broker-doc".into();
    later.citation.observed_on = "2026-01-03".into();
    src.incident_associations.push(later);
    assert!(
        compile(
            &request(json!({"kind":"incident_associations","units":["unit-a"]})),
            &src
        )
        .is_ok(),
        "dated corroboration retained, counts distinct references"
    );
}

#[test]
fn property_normalization_keeps_complete_gold_and_removes_only_runtime_as_of() {
    let req = request(invoice_question());
    let mut row = answer();
    row["answer"]["payment_acknowledgments"] =
        serde_json::to_value(&evidence().payment_acknowledgments).expect("facts serialize");
    let normalized = normalize_rows(&req, std::slice::from_ref(&row)).expect("whole answer");
    assert_eq!(
        normalized[0]["answer"]["payment_acknowledgments"][0]["reported_amount"],
        "11.10"
    );
    assert_eq!(
        normalized[0]["answer"]["payment_acknowledgments"][0]["status"],
        "invoice_reported_paid"
    );
    assert!(normalized[0].get("as_of").is_none());
    let mut missing = row.clone();
    missing["answer"]
        .as_object_mut()
        .expect("answer object")
        .remove("matched_unit_count");
    assert!(
        normalize_rows(&req, &[missing]).is_err(),
        "missing null fields cannot be silently added to gold"
    );
    let mut unknown = row;
    unknown["answer"]["free_claim"] = json!("current pending zero");
    assert!(normalize_rows(&req, &[unknown]).is_err());
}

#[test]
fn property_measurements_bind_evidence_snapshot_question_unit_and_full_supplied_answer() {
    let req = request(invoice_question());
    let src = evidence();
    let draft = compile(&req, &src).expect("draft");
    let mut row = answer();
    row["answer"]["payment_acknowledgments"] =
        serde_json::to_value(&src.payment_acknowledgments).expect("facts serialize");
    row["answer"]["payment_acknowledgments"][0]["status"] = json!("payment_recorded");
    let mut set = PropertyMeasurementSet {
        model_digest: draft.model_digest,
        query_key: draft.query_definition.query_key,
        query_version: 1,
        parameters: draft.parameters,
        unit: ANSWER_UNIT.into(),
        rows: vec![row],
    };
    let supplied = validate_measurement_set(&req, &src, &set).expect("typed independent gold");
    assert_eq!(
        supplied[0]["answer"]["payment_acknowledgments"][0]["status"], "payment_recorded",
        "normalizer must not replace supplied gold with source-derived paid status"
    );
    set.unit = "CAD".into();
    assert_eq!(
        validate_measurement_set(&req, &src, &set)
            .expect_err("whole answer unit")
            .code(),
        "measurement_binding_mismatch"
    );
}

#[test]
fn property_all_supported_question_families_compile_against_synthetic_coverage() {
    let src = evidence();
    for question in [
        invoice_question(),
        json!({"kind":"selected_invoice_reconciliation","invoices":[{"supplier_key":"supplier-sample","invoice_number":"INV-SAMPLE"}]}),
        json!({"kind":"dated_intercom_observations","units":["unit-a"],"through_date":"2026-01-02"}),
        json!({"kind":"incident_associations","units":["unit-a"]}),
    ] {
        let draft = compile(&request(question), &src).expect("historical family compiles");
        assert!(draft
            .query_definition
            .sql_text
            .contains("company_business_source_snapshots"));
    }
}

#[test]
fn property_postgres_fixture_exports_only_synthetic_inputs_and_compiler_sql() {
    let mut source = evidence();
    source.heating_annexes.push(serde_json::from_value(json!({"observation_id":"annex-observation","building_key":"building-sample","annex_key":"annex-sample","units":["unit-a","unit-b"],"citation":citation("annex-doc")})).expect("synthetic annex"));
    // Repeated documentary evidence for one reference remains separate provenance.
    let mut document = source
        .documents
        .iter()
        .find(|v| v.document_id == "broker-doc")
        .expect("source doc")
        .clone();
    document.document_id = "broker-doc-later".into();
    source.documents.push(document);
    let mut later = source.incident_associations[0].clone();
    later.observation_id = "incident-observation-later".into();
    later.citation.document_id = "broker-doc-later".into();
    later.citation.observed_on = "2026-01-03".into();
    source.incident_associations.push(later);
    let questions = [
        invoice_question(),
        json!({"kind":"selected_invoice_reconciliation","invoices":[{"supplier_key":"supplier-sample","invoice_number":"INV-SAMPLE"}]}),
        json!({"kind":"dated_intercom_observations","units":["unit-a"],"through_date":"2026-01-02"}),
        json!({"kind":"incident_associations","units":["unit-a"]}),
        json!({"kind":"heating_annex_coverage","annex_key":"annex-sample","units":[]}),
    ];
    let cases: Vec<_> = questions
        .into_iter()
        .map(|question| {
            let request = request(question);
            validate_snapshot_for_query(&request, &source, "2026-01-03T00:00:00Z")
                .expect("historical synthetic capture");
            let candidate = compile(&request, &source).expect("supported source");
            json!({"request":request,"candidate":candidate})
        })
        .collect();
    assert_eq!(cases.len(), 5, "every supported family has real SQL");
    if let Ok(path) = std::env::var("HSM_PROPERTY_TEST_FIXTURE_PATH") {
        std::fs::write(
            path,
            serde_json::to_vec_pretty(&json!({"source":source,"cases":cases}))
                .expect("synthetic fixture serializes"),
        )
        .expect("write requested private synthetic fixture");
    }
}
