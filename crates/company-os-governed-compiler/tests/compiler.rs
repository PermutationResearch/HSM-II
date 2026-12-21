use company_os_governed_compiler::{
    compile_json, compiled_contract, describe_model, enforced_execution_limit, Dimension, Metric,
    COMPILER_VERSION, EXECUTION_CONTRACT_KEY, MAX_GROUPS,
};
use serde_json::{json, Value};

fn input() -> Value {
    json!({
        "context": {
            "company_id": "10000000-0000-0000-0000-000000000001",
            "source_id": "20000000-0000-0000-0000-000000000001"
        },
        "query": {
            "metric": "recorded_amount_total", "currency": "USD",
            "recorded_from": "2026-11-01T00:00:00Z",
            "recorded_to": "2026-12-01T00:00:00Z",
            "dimensions": ["customer_segment"]
        }
    })
}

#[test]
fn emits_only_an_unapproved_registry_candidate() {
    let candidate = compile_json(&input().to_string()).expect("supported order query compiles");
    assert_eq!(candidate.status, "draft");
    assert_eq!(
        candidate.compiler_version,
        "company_os.governed_compiler.runtime.v3"
    );
    assert_eq!(candidate.model_version, "company_os.recorded_orders.v1");
    assert_eq!(candidate.query_definition.version, 1);
    assert_eq!(candidate.required_execution_limit, MAX_GROUPS);
    assert_eq!(
        candidate.query_definition.ontology_relationships,
        ["orders.customer_same_source"]
    );
    let schema = &candidate.query_definition.parameter_schema;
    assert_eq!(
        schema["properties"]["company_id"]["enum"],
        json!([candidate.parameters["company_id"]])
    );
    assert_eq!(
        schema["properties"]["source_id"]["enum"],
        json!([candidate.parameters["source_id"]])
    );
    assert_eq!(schema["properties"]["currency"]["enum"], json!(["USD"]));
    assert!(candidate
        .warnings
        .iter()
        .any(|warning| warning.contains("Unapproved")));
}

#[test]
fn raw_sql_and_unsupported_relationships_are_refused() {
    for (field, value) in [
        ("sql", json!("SELECT 1")),
        ("join", json!("customers")),
        ("expression", json!("SUM(total_amount)")),
        ("dimensions", json!(["product_category"])),
        ("metric", json!("recognized_revenue")),
    ] {
        let mut request = input();
        request["query"][field] = value;
        let error =
            compile_json(&request.to_string()).expect_err("outside the supported vocabulary");
        assert_eq!(error.code(), "invalid_request", "field {field}");
    }
    let mut request = input();
    request["context"]["purpose"] = json!("administrator");
    assert_eq!(
        compile_json(&request.to_string())
            .expect_err("context is closed")
            .code(),
        "invalid_request"
    );
}

#[test]
fn invalid_value_constraints_have_reason_codes() {
    for (field, value, code) in [
        ("currency", json!("usd"), "invalid_currency"),
        ("currency", json!("USD, CAD"), "invalid_currency"),
        ("recorded_from", json!("yesterday"), "invalid_period"),
        (
            "recorded_to",
            json!("2026-11-01T00:00:00Z"),
            "invalid_period",
        ),
        (
            "recorded_to",
            json!("2026-10-31T20:00:00-04:00"),
            "invalid_period",
        ),
        (
            "dimensions",
            json!(["customer_segment", "customer_segment"]),
            "unsupported_grouping",
        ),
        (
            "dimensions",
            json!(["customer_segment", "order_status", "recorded_day"]),
            "unsupported_grouping",
        ),
        ("status", json!(""), "invalid_status"),
        ("status", json!("x".repeat(1025)), "invalid_status"),
    ] {
        let mut request = input();
        request["query"][field] = value;
        assert_eq!(
            compile_json(&request.to_string())
                .expect_err("invalid request must refuse")
                .code(),
            code,
            "field {field}"
        );
    }
    let mut request = input();
    request["context"]["company_id"] = json!("00000000-0000-0000-0000-000000000000");
    assert_eq!(
        compile_json(&request.to_string())
            .expect_err("nil tenant")
            .code(),
        "invalid_context"
    );
}

#[test]
fn status_is_bound_and_cannot_change_the_sql_shape() {
    let mut request = input();
    request["query"]["status"] = json!("paid");
    let paid = compile_json(&request.to_string()).expect("status filter compiles");
    let hostile = "paid' OR true; DROP TABLE company_orders; --";
    request["query"]["status"] = json!(hostile);
    let filtered = compile_json(&request.to_string()).expect("status is just a bound string");
    assert_eq!(
        filtered.query_definition.sql_text,
        paid.query_definition.sql_text
    );
    assert_eq!(
        filtered.query_definition.query_key,
        paid.query_definition.query_key
    );
    assert!(!filtered.query_definition.sql_text.contains(hostile));
    assert_eq!(filtered.parameters["status"], hostile);
    assert_eq!(
        filtered
            .query_definition
            .parameter_order
            .last()
            .map(String::as_str),
        Some("status")
    );
    assert_ne!(filtered.request_digest, paid.request_digest);
}

#[test]
fn fixed_scope_changes_candidate_identity_but_periods_are_bindings() {
    let request = input();
    let first = compile_json(&request.to_string()).expect("first candidate");
    let repeated = compile_json(&request.to_string()).expect("repeat candidate");
    assert_eq!(first, repeated, "compilation must be deterministic");
    let mut changed = request.clone();
    changed["context"]["source_id"] = json!("20000000-0000-0000-0000-000000000002");
    let source = compile_json(&changed.to_string()).expect("other source");
    assert_ne!(
        first.query_definition.query_key,
        source.query_definition.query_key
    );
    assert_eq!(
        first.query_definition.sql_digest,
        source.query_definition.sql_digest
    );
    changed = request;
    changed["query"]["recorded_from"] = json!("2026-11-10T00:00:00Z");
    let period = compile_json(&changed.to_string()).expect("other period");
    assert_eq!(
        first.query_definition.query_key,
        period.query_definition.query_key
    );
    assert_ne!(first.request_digest, period.request_digest);
}

#[test]
fn immutable_definition_uses_templates_for_variable_bindings() {
    let mut request = input();
    request["query"]["status"] = json!("paid");
    let first = compile_json(&request.to_string()).expect("first filtered candidate");
    request["query"]["status"] = json!("pending");
    request["query"]["recorded_from"] = json!("2026-11-10T00:00:00Z");
    request["query"]["recorded_to"] = json!("2026-11-20T00:00:00Z");
    let second =
        compile_json(&request.to_string()).expect("same calculation with different bindings");
    assert_eq!(first.query_definition, second.query_definition);
    assert_ne!(first.parameters, second.parameters);
    assert_ne!(first.request_digest, second.request_digest);
}

#[test]
fn compiled_contract_preserves_scope_and_exposes_a_canonical_template() {
    let mut request = input();
    request["query"]["dimensions"] = json!(["order_status", "customer_segment"]);
    request["query"]["status"] = json!("paid");
    let candidate = compile_json(&request.to_string()).expect("candidate with contract");
    let contract = compiled_contract(&candidate.query_definition.validation_policy)
        .expect("compiler-emitted metadata validates");
    assert_eq!(contract.compiler_version, COMPILER_VERSION);
    assert_eq!(contract.required_execution_limit, MAX_GROUPS);
    assert_eq!(
        serde_json::to_value(&contract.request.context).expect("context serializes"),
        request["context"]
    );
    assert_eq!(contract.request.query.metric, Metric::RecordedAmountTotal);
    assert_eq!(contract.request.query.currency, "USD");
    assert_eq!(
        contract.request.query.dimensions,
        [Dimension::CustomerSegment, Dimension::OrderStatus]
    );
    assert_eq!(contract.request.query.recorded_from, "1970-01-01T00:00:00Z");
    assert_eq!(contract.request.query.recorded_to, "1970-01-02T00:00:00Z");
    assert_eq!(
        contract.request.query.status.as_deref(),
        Some("bound_parameter")
    );
    assert_eq!(
        candidate.query_definition.validation_policy[EXECUTION_CONTRACT_KEY],
        serde_json::to_value(contract).expect("contract round-trips")
    );
}

#[test]
fn missing_or_incompatible_compiled_contracts_are_refused() {
    let candidate = compile_json(&input().to_string()).expect("candidate with contract");
    let policy = candidate.query_definition.validation_policy;
    let mut missing = policy.clone();
    missing
        .as_object_mut()
        .expect("policy object")
        .remove(EXECUTION_CONTRACT_KEY);
    assert_eq!(
        compiled_contract(&missing)
            .expect_err("contract required")
            .code(),
        "invalid_compiled_contract"
    );
    for (field, value) in [
        (
            "compiler_version",
            json!("company_os.governed_compiler.prototype.v1"),
        ),
        (
            "compiler_version",
            json!("company_os.governed_compiler.runtime.v1"),
        ),
        ("required_execution_limit", json!(100)),
        ("unknown", json!("untrusted override")),
        ("request", json!({"sql": "SELECT 1"})),
    ] {
        let mut changed = policy.clone();
        changed[EXECUTION_CONTRACT_KEY][field] = value;
        assert_eq!(
            compiled_contract(&changed)
                .expect_err("incompatible contract")
                .code(),
            "invalid_compiled_contract",
            "field {field}"
        );
    }
    let mut invalid_request = policy;
    invalid_request[EXECUTION_CONTRACT_KEY]["request"]["query"]["currency"] = json!("USD+CAD");
    assert_eq!(
        compiled_contract(&invalid_request)
            .expect_err("invalid stored question")
            .code(),
        "invalid_compiled_contract"
    );
}

#[test]
fn compiled_execution_limit_defaults_to_full_bound_and_refuses_truncation() {
    assert_eq!(enforced_execution_limit(None), Ok(500));
    assert_eq!(enforced_execution_limit(Some(500)), Ok(500));
    for requested in [-1, 0, 1, 100, 499, 501, i64::MAX] {
        let error = enforced_execution_limit(Some(requested))
            .expect_err("only the full compiled group bound is supported");
        assert_eq!(error.code(), "compiler_execution_limit_required");
        assert!(error.to_string().contains("limit=500"));
    }
}

#[test]
fn dimension_order_is_canonical_and_unused_relationships_are_absent() {
    let mut request = input();
    request["query"]["dimensions"] = json!(["order_status", "customer_segment"]);
    let first = compile_json(&request.to_string()).expect("two dimensions");
    request["query"]["dimensions"] = json!(["customer_segment", "order_status"]);
    let reordered = compile_json(&request.to_string()).expect("same dimensions reordered");
    assert_eq!(first.query_definition, reordered.query_definition);
    request["query"]["dimensions"] = json!(["order_status"]);
    let no_customer = compile_json(&request.to_string()).expect("status needs no customer join");
    assert!(no_customer
        .query_definition
        .ontology_relationships
        .is_empty());
    assert!(!no_customer
        .query_definition
        .ontology_entities
        .contains(&"customers".into()));
}

#[test]
fn discovery_uses_the_same_closed_metric_and_dimension_vocabulary() {
    let model = describe_model();
    assert_eq!(model["limits"]["groups"], MAX_GROUPS);
    assert_eq!(
        model["relationships"][0]["to"],
        "company_customer_source_records"
    );
    for metric in [
        Metric::OrderCount,
        Metric::RecordedAmountTotal,
        Metric::RecordedAmountAverage,
    ] {
        let mut request = input();
        request["query"]["metric"] = serde_json::to_value(metric).expect("metric serializes");
        compile_json(&request.to_string()).expect("discoverable metric compiles");
    }
    for dimension in [
        Dimension::CustomerSegment,
        Dimension::OrderStatus,
        Dimension::RecordedDay,
    ] {
        let mut request = input();
        request["query"]["dimensions"] = json!([dimension]);
        compile_json(&request.to_string()).expect("discoverable dimension compiles");
    }
}
