use company_os_governed_compiler::{
    canonical_decimal, compile, compiled_contract, describe_model, normalize_measurements,
    semantic_manifest, semantic_manifest_digest, validate_measurement_set, CanonicalMeasurement,
    CompileRequest, Dimension, MeasurementSet, Metric, EXECUTION_CONTRACT_KEY,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn request() -> CompileRequest {
    serde_json::from_value(json!({
        "context": {
            "company_id": "10000000-0000-0000-0000-000000000001",
            "source_id": "20000000-0000-0000-0000-000000000001"
        },
        "query": {
            "metric": "recorded_amount_total", "currency": "USD",
            "recorded_from": "2026-11-01T00:00:00Z", "recorded_to": "2026-12-01T00:00:00Z",
            "dimensions": ["customer_segment"]
        }
    }))
    .expect("valid supported request")
}

#[test]
fn semantic_snapshot_is_reviewable_and_pinned_in_every_candidate() {
    let candidate = compile(&request()).expect("compiles");
    let manifest = semantic_manifest();
    let digest = semantic_manifest_digest();
    assert_eq!(candidate.semantic_manifest, manifest);
    assert_eq!(candidate.model_digest, digest);
    let contract =
        compiled_contract(&candidate.query_definition.validation_policy).expect("current contract");
    assert_eq!(contract.semantic_manifest, manifest);
    assert_eq!(contract.model_digest, digest);
    assert!(
        contract.query_instance_certification_required,
        "requirements are not certification claims"
    );
    assert_eq!(
        describe_model()["semantic_manifest"],
        serde_json::to_value(&manifest).expect("serializes")
    );
    assert_eq!(describe_model()["model_digest"], digest);
    assert!((5..=10).contains(&manifest.definitions.len()));
    for definition in &manifest.definitions {
        assert!(
            !definition.grain.is_empty(),
            "definition {} needs a grain",
            definition.key
        );
        assert!(
            !definition.evidence.is_empty(),
            "definition {} needs pinned evidence",
            definition.key
        );
        for key in &definition.evidence {
            let evidence = manifest
                .evidence
                .iter()
                .find(|evidence| evidence.key == *key)
                .expect("reference resolves");
            assert!(evidence.sha256.starts_with("sha256:"));
            assert!(
                !evidence.path.starts_with('/'),
                "source pins must be portable repository paths"
            );
        }
    }
    let relationship = manifest
        .definitions
        .iter()
        .find_map(|definition| definition.relationship.as_ref())
        .expect("known customer relationship");
    assert_eq!(relationship.to, "company_customer_source_records");
    assert_eq!(
        relationship.keys.len(),
        3,
        "tenant/source/external identity are all required"
    );
}

#[test]
fn altered_or_missing_semantic_pins_are_refused() {
    let policy = compile(&request())
        .expect("candidate")
        .query_definition
        .validation_policy;
    let mut altered_digest = policy.clone();
    altered_digest[EXECUTION_CONTRACT_KEY]["model_digest"] = json!("sha256:forged");
    let mut altered_snapshot = policy.clone();
    altered_snapshot[EXECUTION_CONTRACT_KEY]["semantic_manifest"]["definitions"][0]["grain"] =
        json!("one invoice");
    let mut missing_digest = policy.clone();
    missing_digest[EXECUTION_CONTRACT_KEY]
        .as_object_mut()
        .expect("object")
        .remove("model_digest");
    let mut old_compiler = policy.clone();
    old_compiler[EXECUTION_CONTRACT_KEY]["compiler_version"] =
        json!("company_os.governed_compiler.runtime.v2");
    let mut disabled_requirement = policy.clone();
    disabled_requirement[EXECUTION_CONTRACT_KEY]["query_instance_certification_required"] =
        json!(false);
    for policy in [
        altered_digest,
        altered_snapshot,
        missing_digest,
        old_compiler,
        disabled_requirement,
    ] {
        assert_eq!(
            compiled_contract(&policy)
                .expect_err("unreviewed semantic pin")
                .code(),
            "invalid_compiled_contract"
        );
    }
}

#[test]
fn all_metrics_expose_decimal_string_values_and_explicit_source_projection() {
    for metric in [
        Metric::OrderCount,
        Metric::RecordedAmountTotal,
        Metric::RecordedAmountAverage,
    ] {
        let mut request = request();
        request.query.metric = metric;
        let definition = compile(&request)
            .expect("supported metric")
            .query_definition;
        assert_eq!(
            definition.result_schema["properties"]["value"]["type"],
            "string"
        );
        assert_eq!(
            definition.result_schema["properties"]["value"]["format"],
            "decimal-string"
        );
        assert!(
            definition.sql_text.contains("value::text AS value"),
            "JSON transport must retain exact SQL numeric text"
        );
        assert!(
            !definition.sql_text.contains("o.*"),
            "readonly source grants require explicit projected columns"
        );
        assert_eq!(
            definition.result_schema["required"],
            json!(["value", "as_of", "customer_segment"])
        );
    }
}

#[test]
fn normalizer_preserves_large_and_fractional_decimal_digits_without_rounding() {
    let cases = [
        ("9007199254740993.2500", "9007199254740993.25"),
        (
            "0.123456789012345678901234567890",
            "0.12345678901234567890123456789",
        ),
        ("-00012.00000100", "-12.000001"),
        ("-0.000", "0"),
        ("000", "0"),
    ];
    for (input, expected) in cases {
        assert_eq!(
            canonical_decimal(input).expect("plain decimal string"),
            expected
        );
        let rows = normalize_measurements(
            &request(),
            &[json!({"customer_segment": "a", "value": input})],
        )
        .expect("plain decimal string");
        assert_eq!(rows[0].value, expected, "input {input}");
    }
}

#[test]
fn normalizer_refuses_json_numbers_and_non_plain_decimal_forms() {
    for value in [
        json!(123),
        json!(0.1),
        Value::Null,
        json!("1e3"),
        json!("+1"),
        json!(".1"),
        json!("1."),
        json!("NaN"),
        json!(" 1"),
        json!("1,25"),
        json!(""),
    ] {
        let error = normalize_measurements(
            &request(),
            &[json!({"customer_segment": "a", "value": value})],
        )
        .expect_err("no lossy or ambiguous numeric representation");
        assert_eq!(error.code(), "invalid_measurements", "value {value}");
    }
}

#[test]
fn normalizer_refuses_incomplete_unknown_and_nontext_dimension_fields() {
    for row in [
        json!({"value": "1"}),
        json!({"customer_segment": "a", "order_status": "paid", "value": "1"}),
        json!({"customer_segment": 1, "value": "1"}),
        json!({"customer_segment": "a", "value": "1", "as_of": 123}),
    ] {
        assert_eq!(
            normalize_measurements(&request(), std::slice::from_ref(&row))
                .expect_err("closed grain")
                .code(),
            "invalid_measurements",
            "row {row}"
        );
    }
    assert!(
        normalize_measurements(&request(), &[]).is_err(),
        "empty equality cannot establish reconciliation"
    );
    let excessive = vec![json!({"customer_segment": "a", "value": "1"}); 501];
    assert!(
        normalize_measurements(&request(), &excessive).is_err(),
        "comparison cannot bypass the compiled group bound"
    );
}

#[test]
fn normalizer_sorts_exact_grain_and_ignores_only_volatile_as_of() {
    let rows = [
        json!({"customer_segment": "z", "value": "1.00", "as_of": "later"}),
        json!({"customer_segment": null, "value": "-0"}),
        json!({"customer_segment": "a", "value": "2", "as_of": null}),
    ];
    let normalized = normalize_measurements(&request(), &rows).expect("complete grains");
    assert_eq!(
        normalized
            .iter()
            .map(|row| row.dimensions[&Dimension::CustomerSegment].as_deref())
            .collect::<Vec<_>>(),
        [None, Some("a"), Some("z")]
    );
    assert_eq!(
        normalized
            .iter()
            .map(|row| row.value.as_str())
            .collect::<Vec<_>>(),
        ["0", "2", "1"]
    );
    let duplicate = [
        rows[0].clone(),
        json!({"customer_segment": "z", "value": "2"}),
    ];
    assert_eq!(
        normalize_measurements(&request(), &duplicate)
            .expect_err("duplicate grain")
            .code(),
        "invalid_measurements"
    );
}

#[test]
fn reconciliation_sets_require_exact_admitted_context_and_normalize_typed_rows() {
    let request = request();
    let candidate = compile(&request).expect("candidate");
    let set = MeasurementSet {
        model_digest: candidate.model_digest,
        query_key: candidate.query_definition.query_key,
        query_version: 1,
        parameters: candidate.parameters,
        unit: "USD".into(),
        rows: vec![CanonicalMeasurement {
            dimensions: BTreeMap::from([(Dimension::CustomerSegment, Some("a".into()))]),
            value: "001.2500".into(),
        }],
    };
    assert_eq!(
        validate_measurement_set(&request, &set).expect("exact bindings")[0].value,
        "1.25"
    );
    let serialized = serde_json::to_value(&set).expect("typed set serializes");
    for (field, value) in [
        ("model_digest", json!("sha256:other")),
        ("query_key", json!("other")),
        ("query_version", json!(2)),
        ("parameters", json!({})),
        ("unit", json!("CAD")),
    ] {
        let mut altered = serialized.clone();
        altered[field] = value;
        let altered = serde_json::from_value(altered).expect("typed but mismatched binding");
        assert_eq!(
            validate_measurement_set(&request, &altered)
                .expect_err("all bindings must agree")
                .code(),
            "measurement_binding_mismatch",
            "field {field}"
        );
    }
    let mut altered = serialized;
    altered["rows"][0]["unknown"] = json!("ignored");
    assert!(
        serde_json::from_value::<MeasurementSet>(altered).is_err(),
        "typed rows are closed too"
    );
}
