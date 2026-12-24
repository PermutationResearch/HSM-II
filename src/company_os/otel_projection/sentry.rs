//! Opt-in Sentry SaaS transport. Build a new wire payload rather than forwarding
//! the internal OpenSearch spans, which can contain names and error text.
use super::{span_id_for, AttrValue, SpanPlan, SpanRole};
use anyhow::{ensure, Context, Result};
use chrono::Utc;
use opentelemetry_proto::tonic::{
    collector::trace::v1::{ExportTraceServiceRequest, ExportTraceServiceResponse},
    common::v1::{any_value::Value, AnyValue, InstrumentationScope, KeyValue},
    resource::v1::Resource,
    trace::v1::{span::SpanKind, status::StatusCode, ResourceSpans, ScopeSpans, Span, Status},
};
use prost::Message;
use reqwest::{header::HeaderValue, Client, Url};
use std::time::Duration;
use uuid::Uuid;

pub struct SentryExporter {
    client: Client,
    endpoint: Url,
    auth: HeaderValue,
    pub(super) company_id: Uuid,
}

impl SentryExporter {
    pub fn from_env() -> Result<Self> {
        let company =
            std::env::var("HSM_SENTRY_COMPANY_ID").context("HSM_SENTRY_COMPANY_ID is required")?;
        let dsn = std::env::var("HSM_SENTRY_DSN").context("HSM_SENTRY_DSN is required")?;
        Self::new(
            &dsn,
            company.parse().context("invalid HSM_SENTRY_COMPANY_ID")?,
        )
    }

    pub fn new(dsn: &str, company_id: Uuid) -> Result<Self> {
        let dsn = Url::parse(dsn.trim()).context("invalid Sentry DSN")?;
        let host = dsn.host_str().unwrap_or_default();
        let project = dsn.path().trim_matches('/');
        let key = dsn.username();
        ensure!(
            dsn.scheme() == "https"
                && host.contains(".ingest.")
                && host.ends_with(".sentry.io")
                && dsn.password().is_none()
                && dsn.port().is_none()
                && !key.is_empty()
                && key.bytes().all(|c| c.is_ascii_alphanumeric())
                && !project.is_empty()
                && project.bytes().all(|c| c.is_ascii_digit()),
            "expected a public Sentry SaaS project DSN"
        );
        let endpoint = Url::parse(&format!(
            "https://{host}/api/{project}/integration/otlp/v1/traces"
        ))?;
        let mut auth = HeaderValue::from_str(&format!("sentry sentry_key={key}"))?;
        auth.set_sensitive(true);
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(10))
            .build()?;
        Ok(Self {
            client,
            endpoint,
            auth,
            company_id,
        })
    }

    /// Send one synthetic, clearly labelled conversation through the same wire path.
    /// The returned id is the trace id, not proof of downstream indexing.
    pub async fn smoke(&self) -> Result<Uuid> {
        let run_id = Uuid::new_v4();
        let plans = smoke_plans(run_id);
        self.send(self.company_id, run_id, &plans, true).await?;
        Ok(run_id)
    }

    pub(super) async fn send(
        &self,
        company_id: Uuid,
        conversation: Uuid,
        plans: &[SpanPlan],
        synthetic: bool,
    ) -> Result<()> {
        ensure!(company_id == self.company_id, "Sentry company mismatch");
        let payload = request(conversation, plans, synthetic).encode_to_vec();
        let response = self
            .client
            .post(self.endpoint.clone())
            .header("x-sentry-auth", self.auth.clone())
            .header("content-type", "application/x-protobuf")
            .body(payload)
            .send()
            .await?;
        ensure!(
            response.status().is_success(),
            "Sentry HTTP {}",
            response.status()
        );
        if response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|mime| mime.starts_with("application/x-protobuf"))
        {
            let ack = ExportTraceServiceResponse::decode(response.bytes().await?)?;
            if let Some(partial) = ack.partial_success {
                ensure!(
                    partial.rejected_spans == 0,
                    "Sentry rejected {} spans",
                    partial.rejected_spans
                );
            }
        }
        Ok(())
    }
}

fn attr(key: &str, value: Value) -> KeyValue {
    KeyValue {
        key: key.to_owned(),
        value: Some(AnyValue { value: Some(value) }),
    }
}

fn text(key: &str, value: &str) -> KeyValue {
    attr(key, Value::StringValue(value.to_owned()))
}

// Only bounded operational identifiers. Do not send arbitrary strings, paths,
// agent display names, raw errors, tool arguments, messages, or fallback text.
fn label<'a>(plan: &'a SpanPlan, key: &str) -> Option<&'a str> {
    let AttrValue::Str(value) = plan.attr(key)? else {
        return None;
    };
    let valid = !value.is_empty()
        && value.len() <= 96
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-:/".contains(&c))
        && !value.contains("..")
        && !value.contains("//")
        && !["sk-", "sk_", "ghp_", "e2b_", "sntrys_", "Bearer"]
            .iter()
            .any(|s| value.starts_with(*s));
    valid.then_some(value)
}

fn to_span(plan: &SpanPlan, conversation: Uuid, agent: &str, synthetic: bool) -> Span {
    let op = plan.role.operation_name();
    let (kind, category, name) = match plan.role {
        SpanRole::Agent => (SpanKind::Server, "agent", agent),
        SpanRole::Llm => (
            SpanKind::Client,
            "ai_client",
            label(plan, "gen_ai.request.model").unwrap_or("unknown"),
        ),
        SpanRole::Tool => (
            SpanKind::Internal,
            "tool",
            label(plan, "gen_ai.tool.name").unwrap_or("unknown"),
        ),
    };
    let mut fields = vec![
        text("sentry.op", &format!("gen_ai.{op}")),
        text("gen_ai.operation.name", op),
        text("gen_ai.operation.type", category),
        text("gen_ai.agent.name", agent),
        text("gen_ai.conversation.id", &conversation.to_string()),
        text("hsm.run_id", &Uuid::from_bytes(plan.trace_id).to_string()),
        attr("hsm.synthetic", Value::BoolValue(synthetic)),
    ];
    for key in [
        "gen_ai.request.model",
        "gen_ai.response.model",
        "gen_ai.provider.name",
        "gen_ai.tool.name",
        "hsm.run_status",
        "hsm.error_code",
        "hsm.failure_class",
        "hsm.reason_code",
        "hsm.lane",
        "hsm.event_type",
        "hsm.tool.timing",
        "hsm.external_system",
        "eval.verdict",
    ] {
        if let Some(v) = label(plan, key) {
            fields.push(text(key, v));
        }
    }
    for key in [
        "hsm.event_count",
        "hsm.child_span_count",
        "hsm.dispatch_refusals",
        "hsm.event_seq",
        "hsm.turn_sequence",
        "hsm.tool.output_len",
    ] {
        if let Some(AttrValue::Int(n)) = plan.attr(key) {
            fields.push(attr(key, Value::IntValue(*n)));
        }
    }
    if plan.role == SpanRole::Agent {
        let missing = matches!(plan.attr("hsm.event_count"), Some(AttrValue::Int(0)));
        fields.push(attr(
            "hsm.missing_execution_events",
            Value::BoolValue(missing),
        ));
        if let Some(AttrValue::Float(score)) = plan.attr("eval.score") {
            fields.push(attr("eval.score", Value::DoubleValue(*score)));
        }
    }
    // Per-call usage only. A terminal receipt repeats the aggregate totals.
    if plan.role == SpanRole::Llm {
        for key in [
            "gen_ai.usage.input_tokens",
            "gen_ai.usage.output_tokens",
            "hsm.usage.total_tokens",
        ] {
            if let Some(AttrValue::Int(n)) = plan.attr(key) {
                let wire_key = if key == "hsm.usage.total_tokens" {
                    "gen_ai.usage.total_tokens"
                } else {
                    key
                };
                fields.push(attr(wire_key, Value::IntValue(*n)));
            }
        }
        if let Some(AttrValue::Float(cost)) = plan.attr("hsm.usage.cost_usd") {
            fields.push(attr("gen_ai.cost.total_tokens", Value::DoubleValue(*cost)));
        }
    }
    // Desktop tool observations record names only. The parent turn outcome
    // is not a verified tool result.
    let status = if plan.error.is_some() {
        StatusCode::Error
    } else if plan.attr("hsm.tool.timing").is_some() {
        StatusCode::Unset
    } else {
        StatusCode::Ok
    };
    Span {
        trace_id: plan.trace_id.to_vec(),
        span_id: plan.span_id.to_vec(),
        parent_span_id: plan.parent_span_id.map(|v| v.to_vec()).unwrap_or_default(),
        flags: 1,
        name: format!("{op} {name}"),
        kind: kind as i32,
        start_time_unix_nano: plan.start.timestamp_nanos_opt().unwrap_or_default() as u64,
        end_time_unix_nano: plan.end.timestamp_nanos_opt().unwrap_or_default() as u64,
        attributes: fields,
        status: Some(Status {
            code: status as i32,
            message: String::new(),
        }),
        ..Default::default()
    }
}

fn request(conversation: Uuid, plans: &[SpanPlan], synthetic: bool) -> ExportTraceServiceRequest {
    // Agent display names are customer-controlled. Keep agents distinguishable
    // by their opaque public IDs without exporting those names.
    let agent = plans
        .first()
        .and_then(|root| label(root, "gen_ai.agent.id"))
        .and_then(|id| Uuid::parse_str(id).ok())
        .map(|id| format!("company-os-{id}"))
        .unwrap_or_else(|| "company-os".to_string());
    ExportTraceServiceRequest {
        resource_spans: vec![ResourceSpans {
            resource: Some(Resource {
                attributes: vec![
                    text("service.name", "company-os"),
                    text(
                        "deployment.environment.name",
                        if synthetic { "synthetic" } else { "company-os" },
                    ),
                ],
                ..Default::default()
            }),
            scope_spans: vec![ScopeSpans {
                scope: Some(InstrumentationScope {
                    name: "company-os.ledger".into(),
                    ..Default::default()
                }),
                spans: plans
                    .iter()
                    .map(|p| to_span(p, conversation, &agent, synthetic))
                    .collect(),
                ..Default::default()
            }],
            ..Default::default()
        }],
    }
}

fn smoke_plans(id: Uuid) -> Vec<SpanPlan> {
    let now = Utc::now();
    let span = |seq, role, start, end, attributes| SpanPlan {
        name: String::new(),
        role,
        trace_id: *id.as_bytes(),
        span_id: span_id_for(id, seq),
        parent_span_id: (seq != 0).then_some(span_id_for(id, 0)),
        start: now - chrono::Duration::milliseconds(start),
        end: now - chrono::Duration::milliseconds(end),
        attributes,
        error: None,
    };
    vec![
        span(
            0,
            SpanRole::Agent,
            100,
            0,
            vec![
                ("hsm.event_count", AttrValue::Int(3)),
                ("hsm.run_status", AttrValue::Str("success".into())),
            ],
        ),
        span(
            1,
            SpanRole::Llm,
            95,
            60,
            vec![
                ("gen_ai.request.model", AttrValue::Str("synthetic".into())),
                ("gen_ai.usage.input_tokens", AttrValue::Int(3)),
                ("gen_ai.usage.output_tokens", AttrValue::Int(2)),
            ],
        ),
        span(
            2,
            SpanRole::Tool,
            59,
            40,
            vec![(
                "gen_ai.tool.name",
                AttrValue::Str("synthetic_health".into()),
            )],
        ),
        span(
            3,
            SpanRole::Llm,
            39,
            5,
            vec![("gen_ai.request.model", AttrValue::Str("synthetic".into()))],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    // Verify the published OTLP contract using the same protobuf that crosses
    // the network. The fixtures deliberately contain data only safe locally.
    #[test]
    fn otlp_only_carries_operational_metadata_and_correlated_ai_spans() {
        let id = Uuid::new_v4();
        let conversation = Uuid::new_v4();
        let mut plans = smoke_plans(id);
        plans[0].name = "invoke_agent PRIVATE".into();
        plans[0]
            .attributes
            .push(("gen_ai.agent.name", AttrValue::Str("PRIVATE".into())));
        plans[1]
            .attributes
            .push(("gen_ai.input.messages", AttrValue::Str("PRIVATE".into())));
        plans[2]
            .attributes
            .push(("hsm.error_code", AttrValue::Str("sk-PRIVATE".into())));
        plans[2].error = Some("PRIVATE diagnostic".into());

        let bytes = request(conversation, &plans, false).encode_to_vec();
        assert!(!String::from_utf8_lossy(&bytes).contains("PRIVATE"));
        let decoded = ExportTraceServiceRequest::decode(bytes.as_slice()).unwrap();
        let spans = &decoded.resource_spans[0].scope_spans[0].spans;
        assert_eq!(spans.len(), 4);
        for (span, op) in spans
            .iter()
            .zip(["invoke_agent", "chat", "execute_tool", "chat"])
        {
            assert_eq!(span.trace_id, id.as_bytes());
            assert!(span
                .attributes
                .contains(&text("gen_ai.conversation.id", &conversation.to_string())));
            assert!(span
                .attributes
                .contains(&text("sentry.op", &format!("gen_ai.{op}"))));
        }
        for span in &spans[1..] {
            assert_eq!(span.parent_span_id, spans[0].span_id);
        }
        assert_eq!(
            spans[2].status.as_ref().unwrap().code,
            StatusCode::Error as i32
        );
    }

    #[test]
    fn otlp_flags_missing_events_and_leaves_unverified_tool_outcomes_unknown() {
        let id = Uuid::new_v4();
        let mut plans = smoke_plans(id);
        plans[0].attributes = vec![("hsm.event_count", AttrValue::Int(0))];
        plans[2].attributes.push((
            "hsm.tool.timing",
            AttrValue::Str("turn_end_unknown_start".into()),
        ));
        let payload = request(id, &plans, false);
        let spans = &payload.resource_spans[0].scope_spans[0].spans;
        assert!(spans[0].attributes.contains(&attr(
            "hsm.missing_execution_events",
            Value::BoolValue(true)
        )));
        assert_eq!(
            spans[2].status.as_ref().unwrap().code,
            StatusCode::Unset as i32
        );
    }

    #[test]
    fn refuses_unsafe_sentry_endpoints() {
        for dsn in [
            "http://key@o1.ingest.sentry.io/1",
            "https://key@o1.ingest.sentry.io.invalid/1",
            "https://key:private@o1.ingest.sentry.io/1",
            "https://key@o1.ingest.sentry.io/no-project",
        ] {
            assert!(SentryExporter::new(dsn, Uuid::new_v4()).is_err());
        }
    }
}
