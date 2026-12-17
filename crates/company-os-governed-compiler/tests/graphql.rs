use company_os_governed_compiler::{
    graphql::{self, GovernedQuery, GraphqlQuery},
    property,
};
use serde_json::{json, Value};

fn envelope(document: &str, variables: Value) -> GraphqlQuery {
    serde_json::from_value(json!({"language":"graphql","document":document,"variables":variables}))
        .expect("strict envelope")
}
fn property_query(question: Value) -> Value {
    json!({"snapshot_id":"00000000-0000-0000-0000-000000000003","building_key":"synthetic-building","question":question})
}
fn invoice() -> Value {
    json!({"supplier_key":"synthetic-supplier","invoice_number":"INV-SYNTHETIC"})
}
fn orders() -> Value {
    json!({"metric":"order_count","currency":"CAD","recorded_from":"2026-01-01T00:00:00Z","recorded_to":"2026-01-02T00:00:00Z","dimensions":["customer_segment"],"status":null})
}
fn code(document: &str, variables: Value) -> &'static str {
    graphql::lower(&envelope(document, variables))
        .expect_err("closed frontend refusal")
        .code()
}

#[test]
fn graphql_five_property_questions_lower_to_the_existing_typed_ir() {
    for question in [
        json!({"kind":"selected_invoice_reconciliation","invoices":[invoice()]}),
        json!({"kind":"invoice_payment_review","invoice":invoice()}),
        json!({"kind":"heating_annex_coverage","annex_key":"synthetic-annex","units":[]}),
        json!({"kind":"dated_intercom_observations","units":["unit-a"],"through_date":"2026-01-01"}),
        json!({"kind":"incident_associations","units":["unit-a"]}),
    ] {
        let input = property_query(question);
        let lowered = graphql::lower(&envelope(
            "query($input:PropertyEvidenceInput!){propertyEvidence(input:$input){answer}}",
            json!({"input":input}),
        ))
        .expect("supported historical question");
        let mut typed = input;
        typed["model"] = json!(property::MODEL_VERSION);
        assert_eq!(
            lowered,
            GovernedQuery::Property(serde_json::from_value(typed).expect("existing closed IR"))
        );
    }
}

#[test]
fn graphql_orders_literals_variables_and_named_operation_have_identical_ir() {
    let mut named = envelope(
        "query Orders($input:RecordedOrdersInput!){recordedOrders(input:$input){measurements}}",
        json!({"input":orders()}),
    );
    named.operation_name = Some("Orders".into());
    let literal = envelope(
        r#"{recordedOrders(input:{metric:order_count,currency:"CAD",recorded_from:"2026-01-01T00:00:00Z",recorded_to:"2026-01-02T00:00:00Z",dimensions:[customer_segment],status:null}){measurements}}"#,
        json!({}),
    );
    let expected = GovernedQuery::Orders(serde_json::from_value(orders()).expect("typed orders"));
    assert_eq!(graphql::lower(&named).expect("variables"), expected);
    assert_eq!(graphql::lower(&literal).expect("literal"), expected);
    named.operation_name = Some("Other".into());
    assert_eq!(
        graphql::lower(&named)
            .expect_err("named operation exact")
            .code(),
        "graphql_operation_name_mismatch"
    );
}

#[test]
fn graphql_scalar_enum_types_and_standard_singleton_list_coercion_are_explicit() {
    let mut raw = orders();
    raw["dimensions"] = json!("customer_segment");
    let coerced = graphql::lower(&envelope(
        "query($input:RecordedOrdersInput!){recordedOrders(input:$input){measurements}}",
        json!({"input":raw}),
    ))
    .expect("GraphQL singleton list coercion");
    assert_eq!(
        coerced,
        GovernedQuery::Orders(serde_json::from_value(orders()).expect("typed orders"))
    );
    for document in [
        r#"{recordedOrders(input:{metric:"order_count",currency:"CAD",recorded_from:"a",recorded_to:"b"}){measurements}}"#,
        r#"{recordedOrders(input:{metric:order_count,currency:CAD,recorded_from:"a",recorded_to:"b"}){measurements}}"#,
    ] {
        assert_eq!(code(document, json!({})), "graphql_input_error");
    }
    let mut number = orders();
    number["currency"] = json!(123);
    assert_eq!(
        code(
            "query($input:RecordedOrdersInput!){recordedOrders(input:$input){measurements}}",
            json!({"input":number})
        ),
        "graphql_variable_error"
    );
}

#[test]
fn graphql_defaults_and_nullable_variable_use_follow_declared_types() {
    let query = r#"query($metric:Metric! = order_count,$status:String){recordedOrders(input:{metric:$metric,currency:"CAD",recorded_from:"a",recorded_to:"b",status:$status}){measurements}}"#;
    let GovernedQuery::Orders(lowered) =
        graphql::lower(&envelope(query, json!({}))).expect("defaults and undefined optional field")
    else {
        panic!("orders expected")
    };
    assert_eq!(
        serde_json::to_value(lowered).expect("serializes")["metric"],
        "order_count"
    );
    let nonnull_use = r#"query($currency:String = "CAD"){recordedOrders(input:{metric:order_count,currency:$currency,recorded_from:"a",recorded_to:"b"}){measurements}}"#;
    assert!(
        graphql::lower(&envelope(nonnull_use, json!({}))).is_ok(),
        "non-null default admits nullable declaration at non-null location"
    );
    assert_eq!(
        code(nonnull_use, json!({"currency":null})),
        "graphql_variable_error"
    );
    assert_eq!(
        code(
            &nonnull_use.replace(" = \"CAD\"", ""),
            json!({"currency":"CAD"})
        ),
        "graphql_variable_error",
        "runtime value does not repair nullable declaration"
    );
    assert_eq!(
        code(&query.replace("= order_count", "= $other"), json!({})),
        "graphql_parse_error",
        "defaults cannot reference variables"
    );
}

#[test]
fn graphql_variables_cannot_be_unknown_duplicate_unused_missing_or_mistyped() {
    for (document,variables) in [
        ("query($input:RecordedOrdersInput!,$input:RecordedOrdersInput!){recordedOrders(input:$input){measurements}}",json!({"input":orders()})),
        ("query($input:RecordedOrdersInput!,$unused:String){recordedOrders(input:$input){measurements}}",json!({"input":orders()})),
        ("query($input:RecordedOrdersInput!){recordedOrders(input:$input){measurements}}",json!({"input":orders(),"extra":"x"})),
        ("query($input:RecordedOrdersInput!){recordedOrders(input:$input){measurements}}",json!({})),
        ("query($input:String!){recordedOrders(input:$input){measurements}}",json!({"input":"x"})),
        ("query($input:ID!){recordedOrders(input:$input){measurements}}",json!({"input":"x"})),
        ("{recordedOrders(input:$undeclared){measurements}}",json!({})),
    ] { assert_eq!(code(document,variables),"graphql_variable_error","{document}"); }
}

#[test]
fn graphql_complete_selection_is_mandatory_and_unsupported_execution_forms_refuse() {
    for document in [
        "{alias:recordedOrders(input:{}){measurements}}",
        "{recordedOrders(input:{}) @skip(if:true){measurements}}",
        "{recordedOrders(input:{}){alias:measurements}}",
        "{recordedOrders(input:{}){measurements @skip(if:true)}}",
        "{recordedOrders(input:{}){measurements measurements}}",
        "{recordedOrders(input:{}){measurements{value}}}",
        "{recordedOrders(input:{}){...Partial}}",
        "{recordedOrders(input:{}){measurements} propertyEvidence(input:{}){answer}}",
        "query Q @skip(if:true){recordedOrders(input:{}){measurements}}",
    ] {
        assert_eq!(
            code(document, json!({})),
            "graphql_selection_not_supported",
            "{document}"
        );
    }
    for document in [
        "mutation{recordedOrders(input:{}){measurements}}",
        "subscription{recordedOrders(input:{}){measurements}}",
        "query A{recordedOrders(input:{}){measurements}} query B{recordedOrders(input:{}){measurements}}",
        "query{recordedOrders(input:{}){measurements}} fragment X on RecordedOrdersResult{measurements}",
    ] { assert_eq!(code(document,json!({})),"graphql_operation_not_supported","{document}"); }
    assert_eq!(
        code("{__schema{queryType{name}}}", json!({})),
        "graphql_root_not_supported"
    );
}

#[test]
fn graphql_literal_duplicates_and_arguments_cannot_be_silently_collapsed() {
    for ignored in [
        " ",
        "\t",
        "\r",
        "\n",
        ",",
        "\u{feff}",
        "#comment\r",
        "#comment\n",
    ] {
        let document = format!("{{recordedOrders(input:{{metric{ignored}:order_count,metric{ignored}:recorded_amount_total,currency:\"CAD\",recorded_from:\"a\",recorded_to:\"b\"}}){{measurements}}}}");
        assert_eq!(
            code(&document, json!({})),
            "graphql_input_error",
            "duplicate keys separated by ignored token {ignored:?}"
        );
        let valid = document.replace(&format!("metric{ignored}:order_count,"), "");
        assert!(
            graphql::lower(&envelope(&valid, json!({}))).is_ok(),
            "valid ignored token {ignored:?}"
        );
    }

    assert_eq!(
        code(
            r#"{recordedOrders(input:{metric:order_count,metric:recorded_amount_total}){measurements}}"#,
            json!({})
        ),
        "graphql_input_error"
    );
    assert_eq!(
        code(
            r#"{recordedOrders(input:{currency:"x",currency:"y"}){measurements}}"#,
            json!({})
        ),
        "graphql_input_error"
    );
    for document in [
        "{recordedOrders{measurements}}",
        "{recordedOrders(input:{},input:{}){measurements}}",
        "{recordedOrders(other:{}){measurements}}",
    ] {
        assert_eq!(code(document, json!({})), "graphql_argument_error");
    }
}

#[test]
fn graphql_closed_input_never_discards_authority_sql_or_model_fields() {
    let base = property_query(json!({"kind":"incident_associations","units":["unit-a"]}));
    for key in ["company_id", "source_id", "sql_text", "model"] {
        let mut input = base.clone();
        input[key] = json!("untrusted");
        assert_eq!(
            code(
                "query($input:PropertyEvidenceInput!){propertyEvidence(input:$input){answer}}",
                json!({"input":input})
            ),
            "graphql_variable_error",
            "{key}"
        );
    }
    assert_eq!(
        code(
            r#"{propertyEvidence(input:{snapshot_id:"x",building_key:"b",question:{kind:incident_associations,units:["a"],sql_text:"ignored"}}){answer}}"#,
            json!({})
        ),
        "graphql_input_error"
    );
    let raw = json!({"language":"graphql","document":"{}","context":{}});
    assert!(serde_json::from_value::<GraphqlQuery>(raw).is_err());
}

#[test]
fn graphql_string_comment_and_block_string_punctuation_does_not_change_depth() {
    let query = r##"# {{{[[[( ignored
{recordedOrders(input:{metric:order_count,currency:"CAD",recorded_from:"a",recorded_to:"b",status:"{{{#[[[((}"}){measurements}}"##;
    assert!(graphql::lower(&envelope(query, json!({}))).is_ok());
    let block = r#"{recordedOrders(input:{metric:order_count,currency:"CAD",recorded_from:"a",recorded_to:"b",status:"""{{{#[[[((}"""}){measurements}}"#;
    assert!(graphql::lower(&envelope(block, json!({}))).is_ok());
    assert_eq!(code("query {", json!({})), "graphql_parse_error");
}

#[test]
fn graphql_resource_limits_refuse_before_recursive_parsing_or_expansion() {
    assert_eq!(
        code(&" ".repeat(32769), json!({})),
        "graphql_limit_exceeded"
    );
    assert_eq!(
        code(&format!("{}{}", "{".repeat(17), "}".repeat(17)), json!({})),
        "graphql_limit_exceeded"
    );
    assert_eq!(
        code(
            &format!(
                "query($x:{}String{}){{recordedOrders(input:{{}}){{measurements}}}}",
                "[".repeat(17),
                "]".repeat(17)
            ),
            json!({})
        ),
        "graphql_limit_exceeded"
    );
    let mut raw = orders();
    raw["dimensions"] = json!(vec!["customer_segment"; 501]);
    assert_eq!(
        code(
            "query($input:RecordedOrdersInput!){recordedOrders(input:$input){measurements}}",
            json!({"input":raw})
        ),
        "graphql_limit_exceeded"
    );
    let mut nested = json!(null);
    for _ in 0..17 {
        nested = json!([nested]);
    }
    assert_eq!(code("{}", json!({"deep":nested})), "graphql_limit_exceeded");
}

#[test]
fn graphql_sdl_and_envelope_schema_are_valid_and_reviewable() {
    graphql_parser::parse_schema::<String>(graphql::SDL).expect("published SDL parses");
    let schema = graphql::query_schema();
    assert_eq!(schema["additionalProperties"], false);
    let description = schema["properties"]["document"]["description"]
        .as_str()
        .expect("examples");
    assert!(description.contains("PropertyEvidenceInput!"));
    assert!(description.contains("RecordedOrdersInput!"));
}

#[test]
fn graphql_cr_comment_cannot_hide_duplicate_input_fields_from_the_guard() {
    let document = "#comment\r{recordedOrders(input:{metric:order_count,metric:recorded_amount_total,currency:\"CAD\",recorded_from:\"a\",recorded_to:\"b\"}){measurements}}";
    assert_eq!(code(document, json!({})), "graphql_input_error");
}

#[test]
fn graphql_block_string_escaped_triples_follow_the_parser_boundary() {
    let prefix = r#"{recordedOrders(input:{metric:order_count,currency:"CAD",recorded_from:"a",recorded_to:"b",status:"""prefix"#;
    let suffix = r#" {{{ duplicate:one duplicate:two suffix"""}){measurements}}"#;
    for slashes in [1, 2] {
        for quotes in [3, 4, 5] {
            let document = format!(
                "{prefix}{}{suffix}",
                "\\".repeat(slashes) + &"\"".repeat(quotes)
            );
            assert!(
                graphql::lower(&envelope(&document, json!({}))).is_ok(),
                "escaped triple consumes nonoverlapping tokens: {slashes} slashes, {quotes} quotes"
            );
        }
    }
}

#[test]
fn graphql_explicit_null_dimensions_refuse_without_rewriting_domain_semantics() {
    let mut input = orders();
    input["dimensions"] = Value::Null;
    assert_eq!(
        code(
            "query($input:RecordedOrdersInput!){recordedOrders(input:$input){measurements}}",
            json!({"input":input})
        ),
        "graphql_input_error"
    );
    let mut omitted = orders();
    omitted
        .as_object_mut()
        .expect("input object")
        .remove("dimensions");
    let GovernedQuery::Orders(query) = graphql::lower(&envelope(
        "query($input:RecordedOrdersInput!){recordedOrders(input:$input){measurements}}",
        json!({"input":omitted}),
    ))
    .expect("omitted dimensions use existing default") else {
        panic!("orders expected")
    };
    assert!(query.dimensions.is_empty());
    assert_eq!(
        query.status, None,
        "explicit nullable status remains supported"
    );
}

#[test]
fn graphql_bound_properties_lower_with_explicit_intake_modes_and_exact_integer_seconds() {
    let mut input = property_query(json!({"kind":"incident_associations","units":["unit-a"]}));
    input["freshness"] = json!({"mode":"historical_snapshot"});
    let document =
        "query($input:BoundPropertyEvidenceInput!){boundPropertyEvidence(input:$input){answer}}";
    let lowered =
        graphql::lower(&envelope(document, json!({"input":input}))).expect("bound history");
    let mut expected = input.clone();
    expected["model"] = json!(property::bound::MODEL_VERSION);
    assert_eq!(
        lowered,
        GovernedQuery::BoundProperty(serde_json::from_value(expected).expect("typed bound query"))
    );
    let literal = r#"{boundPropertyEvidence(input:{snapshot_id:"00000000-0000-0000-0000-000000000003",building_key:"synthetic-building",question:{kind:incident_associations,units:["unit-a"]},freshness:{mode:recent_snapshot,max_age_seconds:60}}){answer}}"#;
    assert!(graphql::lower(&envelope(literal, json!({}))).is_ok());
    for seconds in [json!(1.5), json!("60"), json!(2147483648i64)] {
        input["freshness"] = json!({"mode":"recent_snapshot","max_age_seconds":seconds});
        assert_eq!(
            code(document, json!({"input":input})),
            "graphql_variable_error",
            "freshness Int is never rounded or coerced from text"
        );
    }
    assert_eq!(
        code(
            &literal.replace("max_age_seconds:60", "max_age_seconds:60.0"),
            json!({})
        ),
        "graphql_input_error"
    );
}
