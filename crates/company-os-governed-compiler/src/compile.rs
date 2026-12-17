//! Plan and SQL emission for the closed recorded-order model.

use crate::{
    semantic_manifest, semantic_manifest_digest, CompileError, CompileRequest,
    CompiledQueryContract, Dimension, DraftCandidate, QueryDefinition, QueryPlan, COMPILER_VERSION,
    EXECUTION_CONTRACT_KEY, MAX_GROUPS, MODEL_VERSION,
};
use chrono::DateTime;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

fn digest(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

pub(crate) fn validate(request: &CompileRequest) -> Result<(), CompileError> {
    let query = &request.query;
    if request.context.company_id.is_nil() || request.context.source_id.is_nil() {
        return Err(CompileError::new(
            "invalid_context",
            "tenant and source must be non-nil UUIDs",
        ));
    }
    if query.currency.len() != 3 || !query.currency.bytes().all(|byte| byte.is_ascii_uppercase()) {
        return Err(CompileError::new(
            "invalid_currency",
            "one uppercase three-letter currency is required",
        ));
    }
    if query.recorded_from.len() > 64 || query.recorded_to.len() > 64 {
        return Err(CompileError::new(
            "invalid_period",
            "timestamps must fit the registry's 64-byte parameter contract",
        ));
    }
    let from = DateTime::parse_from_rfc3339(&query.recorded_from)
        .map_err(|_| CompileError::new("invalid_period", "recorded_from must be RFC3339"))?;
    let to = DateTime::parse_from_rfc3339(&query.recorded_to)
        .map_err(|_| CompileError::new("invalid_period", "recorded_to must be RFC3339"))?;
    if from >= to || from.timestamp() < 0 || to.timestamp() > 253_402_300_799 {
        return Err(CompileError::new(
            "invalid_period",
            "recorded period must increase within years 1970–9999",
        ));
    }
    if query.dimensions.len() > 2
        || query.dimensions.iter().collect::<BTreeSet<_>>().len() != query.dimensions.len()
    {
        return Err(CompileError::new(
            "unsupported_grouping",
            "choose at most two distinct supported dimensions",
        ));
    }
    if query
        .status
        .as_ref()
        .is_some_and(|status| status.is_empty() || status.len() > 1024 || status.contains('\0'))
    {
        return Err(CompileError::new(
            "invalid_status",
            "status must contain 1–1024 UTF-8 bytes without a NUL character",
        ));
    }
    Ok(())
}

pub(crate) fn compile(request: &CompileRequest) -> Result<DraftCandidate, CompileError> {
    validate(request)?;
    let query = &request.query;
    let model_digest = semantic_manifest_digest();
    let customer_join = query.dimensions.contains(&Dimension::CustomerSegment);
    // Canonical dimension order gives semantically identical grouping requests the same SQL.
    let dimensions: BTreeSet<_> = query.dimensions.iter().copied().collect();
    let sql_text = emit_sql(request, &dimensions, customer_join);
    let sql_digest = digest(sql_text.as_bytes());
    let mut properties = Map::new();
    let mut parameters = Map::new();
    let mut parameter_order = Vec::new();
    for (name, value, fixed) in [
        ("company_id", request.context.company_id.to_string(), true),
        ("source_id", request.context.source_id.to_string(), true),
        ("currency", query.currency.clone(), true),
        ("recorded_from", query.recorded_from.clone(), false),
        ("recorded_to", query.recorded_to.clone(), false),
    ] {
        let schema = if fixed {
            json!({"type": "string", "enum": [value]})
        } else {
            json!({"type": "string", "minLength": 1, "maxLength": 64})
        };
        properties.insert(name.into(), schema);
        parameters.insert(name.into(), Value::String(value));
        parameter_order.push(name.to_string());
    }
    if let Some(status) = &query.status {
        properties.insert(
            "status".into(),
            json!({"type": "string", "minLength": 1, "maxLength": 1024}),
        );
        parameters.insert("status".into(), Value::String(status.clone()));
        parameter_order.push("status".into());
    }
    let parameter_schema = json!({
        "type": "object", "properties": properties,
        "required": parameter_order, "additionalProperties": false
    });
    let key_digest = digest(
        json!([
            COMPILER_VERSION,
            MODEL_VERSION,
            model_digest,
            sql_text,
            parameter_schema
        ])
        .to_string()
        .as_bytes(),
    );
    let request_digest = digest(
        json!([COMPILER_VERSION, MODEL_VERSION, model_digest, request])
            .to_string()
            .as_bytes(),
    );
    let mut result_properties = Map::new();
    result_properties.insert(
        "value".into(),
        json!({"type": "string", "format": "decimal-string", "pattern": "^-?[0-9]+(\\.[0-9]+)?$"}),
    );
    result_properties.insert("as_of".into(), json!({"type": "string"}));
    for dimension in &dimensions {
        result_properties.insert(dimension.name().into(), json!({"type": ["string", "null"]}));
    }
    let required_result_columns: Vec<_> = ["value", "as_of"]
        .into_iter()
        .chain(dimensions.iter().map(|dimension| dimension.name()))
        .collect();
    let unit = match query.metric {
        crate::Metric::OrderCount => "orders".to_string(),
        crate::Metric::RecordedAmountTotal => query.currency.clone(),
        crate::Metric::RecordedAmountAverage => format!("{}/order", query.currency),
    };
    let mut entities = vec!["orders".into(), "business_sources".into()];
    let relationships = if customer_join {
        entities.push("customers".into());
        vec!["orders.customer_same_source".into()]
    } else {
        vec![]
    };
    Ok(DraftCandidate {
        status: "draft",
        compiler_version: COMPILER_VERSION,
        model_version: MODEL_VERSION,
        semantic_manifest: semantic_manifest(),
        model_digest,
        request_digest,
        plan: QueryPlan {
            grain: "one stored company_orders.id",
            metric: query.metric,
            dimensions: dimensions.iter().copied().collect(),
            relationships: relationships.clone(),
            aggregation: query.metric.expression(),
        },
        query_definition: QueryDefinition {
            query_key: format!("orders.v1.{}", key_digest.trim_start_matches("sha256:")),
            version: 1,
            sql_text,
            sql_digest,
            parameter_order,
            parameter_schema,
            result_schema: json!({"type": "object", "properties": result_properties, "required": required_result_columns, "additionalProperties": false}),
            units: json!({"value": unit}),
            ontology_version: MODEL_VERSION.into(),
            ontology_entities: entities,
            ontology_relationships: relationships,
            definition_versions: json!({"recorded_orders": MODEL_VERSION, (query.metric.key()): MODEL_VERSION, "compiler": COMPILER_VERSION}),
            validation_policy: json!({
                (EXECUTION_CONTRACT_KEY): CompiledQueryContract::for_request(request),
                "completeness": {"min_rows": 1, "max_rows": MAX_GROUPS},
                "freshness": {"as_of_column": "as_of", "max_age_seconds": 86400},
                "quality_checks": [],
                "no_quality_checks_reason": "Draft prototype has inline source, cardinality, amount and group-count checks. Persistent quality-check integration requires operator review.",
                "reconciliation": {"required": false, "reason": "The legacy quality-check reconciliation mechanism is not used by this compiled definition. V3 runtime execution separately requires an exact query-instance certificate over authoritative expected measurements and current admitted bindings."}
            }),
        },
        parameters: Value::Object(parameters),
        required_execution_limit: MAX_GROUPS,
        warnings: vec![
            "Unapproved compiler output: approval and execution require the authenticated runtime; live source reconciliation is not established.".into(),
            "Recorded period is ingestion time; current customer segments are used. Stored amounts are not recognized revenue.".into(),
            "Stored float amounts are converted individually to numeric; decimal-string output preserves that represented value but cannot restore original accounting precision or invent financial rounding.".into(),
            "Null as_of means the result is not publishable (empty/stale source, ambiguous relationship, invalid amount or too many groups).".into(),
            "Registry metadata requires execution limit 500; the consuming runtime must enforce this contract.".into(),
        ],
    })
}

fn emit_sql(
    request: &CompileRequest,
    dimensions: &BTreeSet<Dimension>,
    customer_join: bool,
) -> String {
    let status_filter = if request.query.status.is_some() {
        "\n      AND o.status = $6::text"
    } else {
        ""
    };
    let customers = if customer_join {
        r#",
customer_keys AS (
    SELECT c.external_id, MAX(c.segment) AS segment, COUNT(*) AS matches
    FROM public.company_customer_source_records c
    WHERE c.company_id = $1::text::uuid AND c.source_id = $2::text::uuid
      AND c.external_id IS NOT NULL
    GROUP BY c.external_id
)"#
    } else {
        ""
    };
    let relationship_health = if customer_join {
        "\n      AND NOT EXISTS (SELECT 1 FROM customer_keys WHERE matches > 1)"
    } else {
        ""
    };
    let amount_health = if request.query.metric.requires_amount() {
        "\n      AND COALESCE(BOOL_AND(amount IS NOT NULL), false)"
    } else {
        ""
    };
    let fields: Vec<_> = dimensions
        .iter()
        .map(|dimension| format!("{} AS {}", dimension.expression(), dimension.name()))
        .collect();
    let fact_dimensions = if fields.is_empty() {
        String::new()
    } else {
        format!(",\n           {}", fields.join(", "))
    };
    let join = if customer_join {
        "\n    LEFT JOIN customer_keys c ON c.external_id = o.customer_external_id"
    } else {
        ""
    };
    let names: Vec<_> = dimensions
        .iter()
        .map(|dimension| dimension.name())
        .collect();
    let select_dimensions = if names.is_empty() {
        String::new()
    } else {
        format!("{}, ", names.join(", "))
    };
    let group_by = if names.is_empty() {
        String::new()
    } else {
        format!("\n    GROUP BY {}", names.join(", "))
    };
    let order_by = if names.is_empty() {
        String::new()
    } else {
        format!(
            "\nORDER BY {}",
            names
                .iter()
                .map(|name| format!("{name} ASC NULLS FIRST"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    format!(
        r#"WITH scoped_orders AS (
    SELECT o.customer_external_id, o.status, o.created_at, o.last_seen_at,
           CASE WHEN o.total_amount IS NOT NULL
                 AND o.total_amount NOT IN ('NaN'::float8, 'Infinity'::float8, '-Infinity'::float8)
                THEN o.total_amount::text::numeric ELSE NULL END AS amount
    FROM public.company_orders o
    WHERE o.company_id = $1::text::uuid AND o.source_id = $2::text::uuid
      AND o.currency = $3::text
      AND o.created_at >= $4::text::timestamptz
      AND o.created_at < $5::text::timestamptz{status_filter}
){customers},
health AS (
    SELECT MIN(o.last_seen_at) AS source_as_of,
           COUNT(*) > 0{amount_health}{relationship_health}
      AND EXISTS (
          SELECT 1 FROM public.company_business_sources s
          WHERE s.company_id = $1::text::uuid AND s.id = $2::text::uuid
      ) AS valid
    FROM scoped_orders o
),
facts AS (
    SELECT o.amount{fact_dimensions}
    FROM scoped_orders o{join}
),
aggregated AS (
    SELECT {select_dimensions}{} AS value
    FROM facts{group_by}
)
SELECT {select_dimensions}value::text AS value,
       CASE WHEN health.valid AND COUNT(*) OVER () <= {MAX_GROUPS}
            THEN health.source_as_of ELSE NULL END AS as_of
FROM aggregated CROSS JOIN health{order_by}"#,
        request.query.metric.expression()
    )
}
