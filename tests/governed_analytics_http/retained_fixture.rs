//! Real retained-byte intake for synthetic records; documentary meaning stays asserted.
use super::property_fixture::*;
use super::*;
use base64::Engine as _;
use std::collections::BTreeMap;

pub(super) struct RetainedFixture {
    pub(super) property: PropertyFixture,
    pub(super) upload: Value,
    pub(super) request: Value,
    pub(super) captured_at: chrono::DateTime<Utc>,
    digests: BTreeMap<String, String>,
}

fn rebind(value: &mut Value, digests: &BTreeMap<String, String>) {
    match value {
        Value::Object(fields) => {
            if let Some(id) = fields
                .get("document_id")
                .and_then(Value::as_str)
                .map(str::to_owned)
            {
                if fields.contains_key("digest") {
                    fields.insert("digest".into(), json!(digests.get(&id).unwrap()));
                }
            }
            for child in fields.values_mut() {
                rebind(child, digests);
            }
        }
        Value::Array(values) => {
            for child in values {
                rebind(child, digests);
            }
        }
        _ => {}
    }
}

pub(super) fn snapshot_path(f: &Fixture) -> String {
    format!(
        "/api/company/companies/{}/intelligence/enterprise-context/snapshots",
        f.company
    )
}

pub(super) async fn prepare_request(
    authority: &Fixture,
    captured_at: chrono::DateTime<Utc>,
) -> (Value, Value, BTreeMap<String, String>) {
    let mut evidence = synthetic_evidence();
    let mut digests = BTreeMap::new();
    let mut documents = Vec::new();
    for document in evidence["documents"].as_array().unwrap() {
        let id = document["document_id"].as_str().unwrap();
        // The bytes exist first. They are never a hash of the documentary
        // projection or a substitute for the unavailable private originals.
        let bytes = format!("Synthetic source record {id}.\nRetained bytes prove integrity only; documentary meaning remains asserted.\n").into_bytes();
        let digest: String =
            sqlx::query_scalar("SELECT 'sha256:'||encode(sha256($1::bytea),'hex')")
                .bind(&bytes)
                .fetch_one(&authority.admin)
                .await
                .unwrap();
        digests.insert(id.to_owned(), digest);
        documents.push(json!({"document_id":id,"content_base64":base64::engine::general_purpose::STANDARD.encode(&bytes)}));
    }
    rebind(&mut evidence, &digests);
    let manifest = json!({"property_evidence":evidence});
    let manifest_bytes = manifest.to_string().into_bytes();
    let projection_digest: String =
        sqlx::query_scalar("SELECT 'sha256:'||encode(sha256($1::bytea),'hex')")
            .bind(&manifest_bytes)
            .fetch_one(&authority.admin)
            .await
            .unwrap();
    let request = json!({"source_id":authority.source,"snapshot_key":format!("synthetic-retained-{}",Uuid::new_v4()),
            "content_digest":projection_digest,"schema_version":"synthetic.retained.http.v1",
            "classification":"confidential","captured_at":captured_at.to_rfc3339(),"record_counts":{"documents":8},
            "manifest":manifest,"retained_documents":documents});
    (request, manifest["property_evidence"].clone(), digests)
}

impl RetainedFixture {
    pub(super) async fn new(age: Duration) -> Self {
        let authority = Fixture::new().await;
        for scope in ["invoice", "supplier"] {
            authority.policy(scope, "external_report", "allow").await;
        }
        let captured_at = Utc::now() - age;
        let (request, evidence, digests) = prepare_request(&authority, captured_at).await;
        let (status, upload) = authority
            .request(
                &snapshot_path(&authority),
                Some(&authority.reviewer),
                request.clone(),
            )
            .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "retained intake HTTP {status}: {upload}"
        );
        assert_eq!(upload["snapshot"]["evidence_state"], "asserted");
        assert_eq!(
            upload["retained_document_bindings"]["version"],
            "company_os.retained_document_bindings.v1"
        );
        let snapshot = Uuid::parse_str(upload["snapshot"]["id"].as_str().unwrap()).unwrap();
        let property = PropertyFixture {
            authority,
            snapshot,
            evidence,
        };
        Self {
            property,
            upload,
            request,
            captured_at,
            digests,
        }
    }

    pub(super) fn query(&self, question: Value, freshness: Value) -> Value {
        let mut query = self.property.query(question);
        query["model"] = json!("company_os.property_evidence.bound.v1");
        query["freshness"] = freshness;
        query
    }

    pub(super) fn gold(&self, mut hand_gold: Value) -> Value {
        // Only citation digests follow the actual known fixture bytes. All
        // amounts, differences, reference counts and refusals stay hand gold.
        rebind(&mut hand_gold, &self.digests);
        hand_gold
    }

    pub(super) fn fresh_request(&self) -> Value {
        let mut request = self.request.clone();
        request["snapshot_key"] = json!(format!("synthetic-retained-negative-{}", Uuid::new_v4()));
        request
    }

    pub(super) async fn replace_bytes(&self, request: &mut Value, index: usize, bytes: &[u8]) {
        let id = request["retained_documents"][index]["document_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let digest: String =
            sqlx::query_scalar("SELECT 'sha256:'||encode(sha256($1::bytea),'hex')")
                .bind(bytes)
                .fetch_one(&self.property.authority.admin)
                .await
                .unwrap();
        let mut digests = self.digests.clone();
        // Preserve replacements already made to this negative-test request.
        for document in request["manifest"]["property_evidence"]["documents"]
            .as_array()
            .unwrap()
        {
            digests.insert(
                document["document_id"].as_str().unwrap().to_owned(),
                document["digest"].as_str().unwrap().to_owned(),
            );
        }
        digests.insert(id, digest);
        request["retained_documents"][index]["content_base64"] =
            json!(base64::engine::general_purpose::STANDARD.encode(bytes));
        rebind(&mut request["manifest"], &digests);
        let manifest_bytes = request["manifest"].to_string().into_bytes();
        let projection_digest: String =
            sqlx::query_scalar("SELECT 'sha256:'||encode(sha256($1::bytea),'hex')")
                .bind(&manifest_bytes)
                .fetch_one(&self.property.authority.admin)
                .await
                .unwrap();
        request["content_digest"] = json!(projection_digest);
    }

    pub(super) async fn refuse_upload(
        &self,
        request: Value,
        status_expected: StatusCode,
        code: &str,
    ) {
        let f = &self.property.authority;
        let key = request["snapshot_key"].as_str().unwrap().to_string();
        let before = f.refusals().await;
        let (status, body) = f
            .request(&snapshot_path(f), Some(&f.reviewer), request)
            .await;
        assert_eq!(
            status, status_expected,
            "retained intake HTTP {status}: {body}"
        );
        assert_eq!(body["code"], code, "{body}");
        f.assert_refusal_receipt(before, Some(code)).await;
        let rows:i64=sqlx::query_scalar("SELECT count(*) FROM company_business_source_snapshots WHERE company_id=$1 AND snapshot_key=$2")
            .bind(f.company).bind(key).fetch_one(&f.admin).await.unwrap();
        assert_eq!(
            rows, 0,
            "invalid retained intake must roll back the whole snapshot"
        );
    }

    pub(super) fn assert_integrity(body: &Value, expected_count: usize) {
        let integrity = &body["validation"]["query_instance_certification"]["source_integrity"];
        assert_eq!(integrity["status"], "retained_document_bytes_verified");
        assert_eq!(
            integrity["verification"],
            "immutable_database_generated_sha256"
        );
        assert_eq!(integrity["business_claims"], "asserted");
        assert_eq!(integrity["document_count"], expected_count);
    }
}

pub(super) async fn seed_bound_artifact_without_contract(f: &Fixture) -> String {
    // An invalid pre-existing registry artifact, deliberately inserted in the
    // owned fixture rather than admitted through the human approval API.
    let key = format!(
        "synthetic.bound.missing-contract.{}",
        Uuid::new_v4().simple()
    );
    let definition:Uuid=sqlx::query_scalar("INSERT INTO company_analytics_query_definitions(company_id,query_key,created_by) VALUES($1,$2,'synthetic-registry-fixture') RETURNING id")
        .bind(f.company).bind(&key).fetch_one(&f.admin).await.unwrap();
    let sql = "SELECT 5::bigint AS value, now() AS as_of";
    let version:Uuid=sqlx::query_scalar("INSERT INTO company_analytics_query_versions(company_id,definition_id,version,sql_text,sql_digest,parameter_order,parameter_schema,result_schema,units,ontology_version,definition_versions,validation_policy,created_by,ontology_entities,ontology_relationships) VALUES($1,$2,1,$3,'sha256:'||encode(digest($3::text,'sha256'),'hex'),'[]',$4,$5,'{\"value\":\"fixture-count\"}','company_os.property_evidence.bound.v1','{\"property_evidence\":\"company_os.property_evidence.bound.v1\"}',$6,'synthetic-registry-fixture','[\"legacy_fixture_measurement\"]','[]') RETURNING id")
        .bind(f.company).bind(definition).bind(sql)
        .bind(json!({"type":"object","properties":{},"required":[],"additionalProperties":false}))
        .bind(json!({"type":"object","properties":{"value":{"type":"integer"},"as_of":{"type":"string","format":"date-time"}},"required":["value","as_of"],"additionalProperties":false}))
        .bind(json!({"completeness":{"min_rows":1,"max_rows":500},"freshness":{"as_of_column":"as_of","max_age_seconds":86400},
            "quality_checks":[],"no_quality_checks_reason":"Intentionally malformed owned registry fixture.","reconciliation":{"required":false,"reason":"Fixture only."}}))
        .fetch_one(&f.admin).await.unwrap();
    for (sequence, status) in [(1_i32, "draft"), (2, "approved")] {
        sqlx::query("INSERT INTO company_analytics_query_approval_events(company_id,definition_id,version_id,sequence,status,evidence,created_by) VALUES($1,$2,$3,$4,$5,'{\"synthetic_invalid_artifact\":true}','synthetic-registry-fixture')")
            .bind(f.company).bind(definition).bind(version).bind(sequence).bind(status).execute(&f.admin).await.unwrap();
    }
    key
}

pub(super) fn historical() -> Value {
    json!({"mode":"historical_snapshot"})
}
pub(super) fn recent(seconds: u32) -> Value {
    json!({"mode":"recent_snapshot","max_age_seconds":seconds})
}
pub(super) fn bound_graphql(mut query: Value) -> Value {
    query.as_object_mut().unwrap().remove("model");
    json!({"language":"graphql","document":"query BoundCase($input: BoundPropertyEvidenceInput!) { boundPropertyEvidence(input: $input) { answer } }",
        "operation_name":"BoundCase","variables":{"input":query}})
}
