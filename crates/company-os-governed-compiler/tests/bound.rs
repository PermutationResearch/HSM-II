use company_os_governed_compiler::{
    property::{
        self,
        bound::{
            self, BoundCompileRequest, DocumentBindings, RetainedDocumentBinding, SnapshotFreshness,
        },
        PropertyEvidence, PropertyMeasurementSet,
    },
    EXECUTION_CONTRACT_KEY,
};
use serde_json::{json, Value};
use uuid::Uuid;

fn evidence() -> PropertyEvidence {
    serde_json::from_value(json!({"model":property::MODEL_VERSION,"documents":[{"document_id":"synthetic-invoice","building_key":"synthetic-building","digest":format!("sha256:{}","a".repeat(64)),"document_date":"2020-01-01","kind":"invoice"}],"invoice_revisions":[{"observation_id":"synthetic-face","building_key":"synthetic-building","invoice":{"supplier_key":"synthetic-supplier","invoice_number":"INV-SYNTHETIC"},"revision":1,"invoice_date":"2020-01-01","face_total":"12.30","currency":"CAD","citation":{"document_id":"synthetic-invoice","digest":format!("sha256:{}","a".repeat(64)),"locator":"page 1","observed_on":"2020-01-02"}}]})).expect("synthetic asserted evidence")
}
fn bindings() -> DocumentBindings {
    DocumentBindings {
        version: bound::BINDINGS_VERSION.into(),
        documents: vec![RetainedDocumentBinding {
            document_id: "synthetic-invoice".into(),
            retained_document_id: Uuid::from_u128(4),
            digest: format!("sha256:{}", "a".repeat(64)),
            byte_length: 123,
        }],
    }
}
fn request(freshness: Value) -> BoundCompileRequest {
    serde_json::from_value(json!({"context":{"company_id":Uuid::from_u128(1),"source_id":Uuid::from_u128(2)},"query":{"model":bound::MODEL_VERSION,"snapshot_id":Uuid::from_u128(3),"building_key":"synthetic-building","question":{"kind":"invoice_payment_review","invoice":{"supplier_key":"synthetic-supplier","invoice_number":"INV-SYNTHETIC"}},"freshness":freshness}})).expect("closed bound request")
}
fn historical() -> BoundCompileRequest {
    request(json!({"mode":"historical_snapshot"}))
}
fn recent() -> BoundCompileRequest {
    request(json!({"mode":"recent_snapshot","max_age_seconds":60}))
}
fn rows() -> Vec<Value> {
    vec![
        json!({"answer":{"kind":"invoice_payment_review","building_key":"synthetic-building","invoice_revisions":[],"payment_acknowledgments":[],"intercom_observations":[],"incident_associations":[],"insurer_claims":[],"broker_statements":[],"heating_annexes":[],"currency_totals":[],"payment_comparisons":[],"matched_unit_count":null,"broker_incident_reference_count":null,"insurer_claim_reference_count":null,"annex_distinct_unit_count":null,"refusals":["bank_settlement_not_verified"]},"as_of":"2020-01-03T00:00:00Z"}),
    ]
}

#[test]
fn bound_reuses_sql_but_pins_new_model_bindings_and_freshness_identity() {
    let req = historical();
    let src = evidence();
    let docs = bindings();
    let base = property::compile(&req.base_request(), &src).expect("unchanged base");
    let bound = bound::compile(&req, &src, &docs).expect("retained metadata draft");
    assert_eq!(
        bound.query_definition.sql_text, base.query_definition.sql_text,
        "source selection and arithmetic stay identical"
    );
    assert_eq!(bound.parameters, base.parameters);
    assert_ne!(
        bound.query_definition.query_key,
        base.query_definition.query_key
    );
    assert_eq!(
        bound.query_definition.validation_policy["freshness"],
        json!({"mode":"historical_snapshot","as_of_column":"as_of"})
    );
    let contract = bound::compiled_contract(&bound.query_definition.validation_policy)
        .expect("current bound contract");
    assert_eq!(contract.request, req);
    assert_eq!(contract.document_bindings, docs);
    assert!(property::compiled_contract(&bound.query_definition.validation_policy).is_err());
    let changed_mode = bound::compile(&recent(), &src, &docs).expect("different reviewed mode");
    assert_ne!(
        bound.query_definition.query_key,
        changed_mode.query_definition.query_key
    );
    let mut changed_docs = docs;
    changed_docs.documents[0].retained_document_id = Uuid::from_u128(5);
    assert_ne!(
        bound.query_definition.query_key,
        bound::compile(&req, &src, &changed_docs)
            .expect("new retained identity")
            .query_definition
            .query_key
    );
}

#[test]
fn bound_requires_complete_canonical_retained_metadata_without_trust_flags() {
    let src = evidence();
    let mut docs = bindings();
    docs.documents.clear();
    assert_eq!(
        bound::validate_document_bindings(&src, &docs)
            .expect_err("not optional")
            .code(),
        "retained_document_binding_missing"
    );
    let mut wrong = bindings();
    wrong.documents[0].digest = format!("sha256:{}", "b".repeat(64));
    assert_eq!(
        bound::validate_document_bindings(&src, &wrong)
            .expect_err("digest exact")
            .code(),
        "retained_document_digest_mismatch"
    );
    let mut duplicate = bindings();
    duplicate.documents.push(duplicate.documents[0].clone());
    assert_eq!(
        bound::validate_document_bindings(&src, &duplicate)
            .expect_err("no ambiguity")
            .code(),
        "invalid_document_bindings"
    );
    let mut raw = serde_json::to_value(bindings()).expect("bindings serialize");
    raw["verified"] = json!(true);
    assert!(
        serde_json::from_value::<DocumentBindings>(raw).is_err(),
        "caller verified flags never exist"
    );
}

#[test]
fn bound_retained_document_limits_apply_per_document_and_across_the_snapshot() {
    let mut src = evidence();
    let mut docs = bindings();
    docs.documents[0].byte_length = bound::MAX_DOCUMENT_BYTES + 1;
    assert_eq!(
        bound::validate_document_bindings(&src, &docs)
            .expect_err("per document limit")
            .code(),
        "retained_document_size_limit"
    );
    docs = bindings();
    docs.documents[0].byte_length = bound::MAX_DOCUMENT_BYTES;
    for index in 1..5u128 {
        let mut source = src.documents[0].clone();
        source.document_id = format!("synthetic-doc-{index}");
        src.documents.push(source.clone());
        let mut binding = docs.documents[0].clone();
        binding.document_id = source.document_id;
        binding.retained_document_id = Uuid::from_u128(index + 10);
        docs.documents.push(binding);
    }
    assert_eq!(
        bound::validate_document_bindings(&src, &docs)
            .expect_err("aggregate limit")
            .code(),
        "retained_document_size_limit"
    );
    src.documents.pop();
    docs.documents.pop();
    assert!(
        bound::validate_document_bindings(&src, &docs).is_ok(),
        "exact 8MiB boundary"
    );
}

#[test]
fn bound_recent_snapshot_age_uses_exact_duration_without_flooring() {
    let req = recent();
    let src = evidence();
    assert!(
        bound::validate_snapshot_for_query(
            &req,
            &src,
            "2020-01-03T00:00:00Z",
            "2020-01-03T00:01:00Z"
        )
        .is_ok(),
        "inclusive exact boundary"
    );
    assert_eq!(
        bound::validate_snapshot_for_query(
            &req,
            &src,
            "2020-01-03T00:00:00Z",
            "2020-01-03T00:01:00.000000001Z"
        )
        .expect_err("one nanosecond late is stale")
        .code(),
        "source_snapshot_stale"
    );
    assert_eq!(
        bound::validate_snapshot_for_query(
            &req,
            &src,
            "2020-01-03T00:00:00.000000001Z",
            "2020-01-03T00:00:00Z"
        )
        .expect_err("future intake")
        .code(),
        "source_snapshot_future"
    );
}

#[test]
fn bound_historical_intake_never_expires_but_future_capture_and_dates_refuse() {
    let req = historical();
    let src = evidence();
    assert!(
        bound::validate_snapshot_for_query(
            &req,
            &src,
            "2020-01-03T00:00:00Z",
            "2030-01-03T00:00:00Z"
        )
        .is_ok(),
        "old facts remain available under explicit history"
    );
    assert_eq!(
        bound::validate_snapshot_for_query(
            &req,
            &src,
            "2030-01-03T00:00:00Z",
            "2020-01-03T00:00:00Z"
        )
        .expect_err("history does not admit future capture")
        .code(),
        "source_snapshot_future"
    );
    assert_eq!(
        bound::validate_snapshot_for_query(
            &req,
            &src,
            "2020-01-01T00:00:00Z",
            "2030-01-03T00:00:00Z"
        )
        .expect_err("original documentary chronology retained")
        .code(),
        "property_evidence_after_snapshot"
    );
    for seconds in [0, 604801] {
        assert_eq!(
            bound::compile(
                &request(json!({"mode":"recent_snapshot","max_age_seconds":seconds})),
                &src,
                &bindings()
            )
            .expect_err("bounded policy")
            .code(),
            "invalid_snapshot_freshness"
        );
    }
}

#[test]
fn bound_observed_rows_require_the_actual_snapshot_clock_even_for_history() {
    let req = historical();
    let mut actual = rows();
    assert!(bound::validate_row_freshness(
        &req,
        &actual,
        "2020-01-03T00:00:00Z",
        "2030-01-03T00:00:00Z"
    )
    .is_ok());
    actual[0]["as_of"] = json!("2030-01-03T00:00:00Z");
    assert_eq!(
        bound::validate_row_freshness(
            &req,
            &actual,
            "2020-01-03T00:00:00Z",
            "2030-01-03T00:00:00Z"
        )
        .expect_err("runtime now cannot replace old capture")
        .code(),
        "property_snapshot_result_time_mismatch"
    );
    actual[0]["as_of"] = Value::Null;
    assert!(bound::validate_row_freshness(
        &req,
        &actual,
        "2020-01-03T00:00:00Z",
        "2030-01-03T00:00:00Z"
    )
    .is_err());
}

#[test]
fn bound_contracts_refuse_downgrade_and_measurements_bind_full_source_metadata() {
    let req = historical();
    let src = evidence();
    let docs = bindings();
    let draft = bound::compile(&req, &src, &docs).expect("bound draft");
    let mut policy = draft.query_definition.validation_policy.clone();
    policy[EXECUTION_CONTRACT_KEY]["document_integrity"] = json!("asserted");
    assert_eq!(
        bound::compiled_contract(&policy)
            .expect_err("no downgrade variant")
            .code(),
        "invalid_compiled_contract"
    );
    let mut set = PropertyMeasurementSet {
        model_digest: draft.model_digest,
        query_key: draft.query_definition.query_key,
        query_version: 1,
        parameters: draft.parameters,
        unit: property::ANSWER_UNIT.into(),
        rows: rows(),
    };
    let normalized =
        bound::validate_measurement_set(&req, &src, &docs, &set).expect("independent whole gold");
    assert!(normalized[0].get("as_of").is_none());
    assert_eq!(
        normalized[0]["answer"]["refusals"],
        json!(["bank_settlement_not_verified"])
    );
    set.model_digest = property::semantic_manifest_digest();
    assert_eq!(
        bound::validate_measurement_set(&req, &src, &docs, &set)
            .expect_err("old asserted model is distinct")
            .code(),
        "measurement_binding_mismatch"
    );
}

#[test]
fn bound_fresh_intake_does_not_unlock_current_counts_or_payment_actions() {
    for question in [
        json!({"kind":"current_pending_count"}),
        json!({"kind":"current_open_claim_count"}),
        json!({"kind":"payment_action","invoice":{"supplier_key":"synthetic-supplier","invoice_number":"INV-SYNTHETIC"}}),
    ] {
        let mut raw = serde_json::to_value(recent()).expect("request serializes");
        raw["query"]["question"] = question;
        let req: BoundCompileRequest =
            serde_json::from_value(raw).expect("recognized refused kind");
        assert!(
            bound::compile(&req, &evidence(), &bindings()).is_err(),
            "retained bytes and fresh intake never establish business authority"
        );
    }
    assert_eq!(
        historical().query.freshness,
        SnapshotFreshness::HistoricalSnapshot
    );
}
