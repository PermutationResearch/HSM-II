//! Synthetic source declarations and independent gold for the property HTTP seam.
use super::*;

pub(super) const BUILDING: &str = "synthetic-orchard-building";

pub(super) fn selected_question() -> Value {
    json!({"kind":"selected_invoice_reconciliation","invoices":[
        {"supplier_key":"synthetic-utility","invoice_number":"SELECT-11"},
        {"supplier_key":"synthetic-utility","invoice_number":"SELECT-12"}]})
}

pub(super) fn paid_question() -> Value {
    json!({"kind":"invoice_payment_review","invoice":{
        "supplier_key":"synthetic-locksmith","invoice_number":"LOCK-700"}})
}

pub(super) fn intercom_question(through: &str) -> Value {
    json!({"kind":"dated_intercom_observations","units":["301","302","303","304","305","306"],"through_date":through})
}

pub(super) fn incidents_question() -> Value {
    json!({"kind":"incident_associations","units":["201","202","203","204","205"]})
}

pub(super) fn missing_annex_question() -> Value {
    json!({"kind":"heating_annex_coverage","annex_key":"missing-synthetic-annex",
        "units":(401..424).map(|unit|unit.to_string()).collect::<Vec<_>>()})
}

fn empty_answer(kind: &str) -> Value {
    json!({"kind":kind,"building_key":BUILDING,"invoice_revisions":[],"payment_acknowledgments":[],
        "intercom_observations":[],"incident_associations":[],"insurer_claims":[],"broker_statements":[],
        "heating_annexes":[],"currency_totals":[],"payment_comparisons":[],
        "broker_incident_reference_count":null,"insurer_claim_reference_count":null,
        "annex_distinct_unit_count":null,"matched_unit_count":null,"refusals":[]})
}

/// Expected facts select fixed synthetic source rows; all totals, differences,
/// reference counts and limits below are independently hand-written.
pub(super) fn selected_gold() -> Value {
    let source = synthetic_evidence();
    let mut answer = empty_answer("selected_invoice_reconciliation");
    answer["invoice_revisions"] = json!([
        source["invoice_revisions"][0],
        source["invoice_revisions"][1]
    ]);
    answer["currency_totals"] = json!([{"currency":"CAD","invoice_face_total":"30.3",
        "acknowledged_payment_total":null,"reported_invoice_balance_total":null}]);
    answer["refusals"] = json!([
        "bank_settlement_not_verified",
        "no_fresh_payable_inferred",
        "payer_authority_not_established",
        "payment_not_established",
        "vendor_wide_balance_not_established"
    ]);
    json!([{"answer":answer}])
}

pub(super) fn paid_gold() -> Value {
    let source = synthetic_evidence();
    let mut answer = empty_answer("invoice_payment_review");
    answer["invoice_revisions"] = json!([source["invoice_revisions"][2]]);
    answer["payment_acknowledgments"] = source["payment_acknowledgments"].clone();
    answer["payment_comparisons"] = json!([{"invoice":{"supplier_key":"synthetic-locksmith","invoice_number":"LOCK-700"},
        "invoice_revision":1,"payment_observation_id":"paid-ack","face_total":"43.21","payment_amount":"43.20",
        "numeric_amount_difference":"-0.01","effective_payment_currency":null,"payment_currency_basis":"unverified",
        "difference_currency":null,"reported_status":"invoice_reported_paid","reported_invoice_balance":"0"}]);
    answer["refusals"] = json!([
        "amount_difference_cause_not_established",
        "bank_settlement_not_verified",
        "currency_unverified",
        "no_fresh_payable_inferred",
        "payer_authority_not_established",
        "physical_cash_not_verified",
        "vendor_wide_balance_not_established"
    ]);
    json!([{"answer":answer}])
}

pub(super) fn intercom_gold(include_later: bool) -> Value {
    let source = synthetic_evidence();
    let mut answer = empty_answer("dated_intercom_observations");
    answer["intercom_observations"] = json!(
        source["intercom_observations"].as_array().unwrap()[..if include_later { 7 } else { 6 }]
    );
    answer["refusals"] = json!(["current_pending_count_not_established"]);
    json!([{"answer":answer}])
}

pub(super) fn incidents_gold() -> Value {
    let source = synthetic_evidence();
    let mut answer = empty_answer("incident_associations");
    for field in [
        "incident_associations",
        "insurer_claims",
        "broker_statements",
    ] {
        answer[field] = source[field].clone();
    }
    answer["matched_unit_count"] = json!(5);
    answer["broker_incident_reference_count"] = json!(2);
    answer["insurer_claim_reference_count"] = json!(1);
    answer["refusals"] = json!(["current_open_claim_count_not_established"]);
    json!([{"answer":answer}])
}

fn citation(document: &str, digit: char, observed_on: &str) -> Value {
    json!({"document_id":document,"digest":format!("sha256:{}",digit.to_string().repeat(64)),
        "locator":"synthetic fixture section 1","observed_on":observed_on})
}

pub(super) fn synthetic_evidence() -> Value {
    let documents: Vec<Value> = [
        ("face-a", '1', "invoice"), ("face-b", '2', "invoice"),
        ("paid-original", '3', "invoice"), ("paid-receipt", '4', "payment_acknowledgment"),
        ("intercom-early", '5', "intercom_message"), ("intercom-later", '6', "intercom_message"),
        ("broker-links", '7', "broker_message"), ("insurer-link", '8', "insurer_message"),
    ].into_iter().map(|(id,digit,kind)|json!({"document_id":id,"building_key":BUILDING,
        "digest":format!("sha256:{}",digit.to_string().repeat(64)),
        "document_date":match id {"paid-receipt"=>"2026-05-03","intercom-later"=>"2026-05-09",_=>"2026-05-01"},"kind":kind})).collect();
    let selected_a = json!({"supplier_key":"synthetic-utility","invoice_number":"SELECT-11"});
    let selected_b = json!({"supplier_key":"synthetic-utility","invoice_number":"SELECT-12"});
    let paid = json!({"supplier_key":"synthetic-locksmith","invoice_number":"LOCK-700"});
    let invoices: Vec<Value> = [
        ("invoice-a", selected_a, "10.10", Some("CAD"), "face-a", '1'),
        ("invoice-b", selected_b, "20.20", Some("CAD"), "face-b", '2'),
        (
            "invoice-paid",
            paid.clone(),
            "43.21",
            None,
            "paid-original",
            '3',
        ),
    ]
    .into_iter()
    .map(|(id, invoice, total, currency, doc, digit)| {
        json!({"observation_id":id,
        "building_key":BUILDING,"invoice":invoice,"revision":1,"invoice_date":"2026-05-01",
        "face_total":total,"currency":currency,"citation":citation(doc,digit,"2026-05-01")})
    })
    .collect();
    let intercom: Vec<Value> = [
        (
            "comm-301",
            "301",
            "reported_pending",
            "email",
            "intercom-early",
            '5',
            "2026-05-01",
        ),
        (
            "comm-302",
            "302",
            "reported_pending",
            "telephone",
            "intercom-early",
            '5',
            "2026-05-01",
        ),
        (
            "comm-303",
            "303",
            "reported_pending",
            "message",
            "intercom-early",
            '5',
            "2026-05-01",
        ),
        (
            "comm-304",
            "304",
            "reported_completed",
            "email",
            "intercom-early",
            '5',
            "2026-05-01",
        ),
        (
            "comm-305",
            "305",
            "reported_completed",
            "email",
            "intercom-early",
            '5',
            "2026-05-01",
        ),
        (
            "comm-306-early",
            "306",
            "reported_pending",
            "email",
            "intercom-early",
            '5',
            "2026-05-01",
        ),
        (
            "comm-306-later",
            "306",
            "reported_completed",
            "email",
            "intercom-later",
            '6',
            "2026-05-09",
        ),
    ]
    .into_iter()
    .map(|(id, unit, status, channel, doc, digit, date)| {
        json!({"observation_id":id,
        "building_key":BUILDING,"unit":unit,"status":status,"channel":channel,
        "aspect":"management_registration","requested_count":null,
        "citation":citation(doc,digit,date)})
    })
    .collect();
    let associations: Vec<Value> = [
        ("201", "INC-ALPHA"),
        ("202", "INC-ALPHA"),
        ("203", "INC-ALPHA"),
        ("204", "INC-BETA"),
        ("205", "INC-BETA"),
    ]
    .into_iter()
    .map(|(unit, reference)| {
        json!({
        "observation_id":format!("association-{unit}"),"building_key":BUILDING,"unit":unit,
        "broker_incident":{"broker_key":"synthetic-broker","incident_reference":reference},
        "citation":citation("broker-links",'7',"2026-05-01")})
    })
    .collect();
    json!({"model":"company_os.property_evidence.v1","documents":documents,"invoice_revisions":invoices,
        "payment_acknowledgments":[{"observation_id":"paid-ack","building_key":BUILDING,
            "invoice":paid,"acknowledged_on":"2026-05-03","reported_amount":"43.20","currency":null,
            "reported_method":"cash","status":"invoice_reported_paid","reported_invoice_balance":"0","citation":citation("paid-receipt",'4',"2026-05-03")}],
        "intercom_observations":intercom,"incident_associations":associations,
        "insurer_claims":[{"observation_id":"insurer-204","building_key":BUILDING,
            "claim":{"insurer_key":"synthetic-insurer","claim_number":"CLAIM-GAMMA"},"units":["204"],
            "broker_incident":null,"lifecycle":"unknown","event_date":"2026-04-26","citation":citation("insurer-link",'8',"2026-05-01")}],
        "broker_statements":[{"observation_id":"broker-scope","building_key":BUILDING,
            "broker_key":"synthetic-broker","incident_references":["INC-ALPHA","INC-BETA"],
            "status":"no_formal_submission_as_of","as_of_date":"2026-05-01",
            "citation":citation("broker-links",'7',"2026-05-01")}],
        "heating_annexes":[]})
}

pub(super) struct PropertyFixture {
    pub(super) authority: Fixture,
    pub(super) snapshot: Uuid,
    pub(super) evidence: Value,
}

impl PropertyFixture {
    pub(super) async fn private_or_synthetic_input(synthetic: Value) -> Value {
        let Some(path) = std::env::var_os("HSM_ENTICY_PROPERTY_FIXTURE") else {
            return synthetic;
        };
        let bytes = std::fs::read(path).expect("read explicitly supplied private property fixture");
        assert!(
            bytes.len() <= 2 * 1024 * 1024,
            "private fixture must remain bounded"
        );
        let expected_digest = std::env::var("HSM_ENTICY_PROPERTY_FIXTURE_SHA256")
            .expect("owned runner must pin private fixture bytes");
        let admin = Fixture::new().await;
        let actual_digest: String =
            sqlx::query_scalar("SELECT encode(digest($1::bytea,'sha256'),'hex')")
                .bind(&bytes)
                .fetch_one(&admin.admin)
                .await
                .unwrap();
        assert_eq!(
            actual_digest, expected_digest,
            "private fixture changed after runner admission"
        );
        let input: Value = serde_json::from_slice(&bytes).expect("private fixture must be JSON");
        assert!(input["property_evidence"].is_object());
        let cases = input["cases"].as_array().unwrap();
        assert!(
            (5..=16).contains(&cases.len()),
            "private fixture must cover five questions with bounded cases"
        );
        input
    }

    pub(super) async fn new(evidence: Value) -> Self {
        let authority = Fixture::new().await;
        for scope in ["invoice", "supplier"] {
            authority.policy(scope, "external_report", "allow").await;
        }
        let snapshot = Self::record_snapshot(&authority, evidence.clone()).await;
        Self {
            authority,
            snapshot,
            evidence,
        }
    }

    pub(super) async fn record_snapshot(authority: &Fixture, evidence: Value) -> Uuid {
        let manifest = json!({"property_evidence":evidence});
        let digest: String =
            sqlx::query_scalar("SELECT 'sha256:' || encode(digest($1::text, 'sha256'),'hex')")
                .bind(manifest.to_string())
                .fetch_one(&authority.admin)
                .await
                .unwrap();
        let path = format!(
            "/api/company/companies/{}/intelligence/enterprise-context/snapshots",
            authority.company
        );
        let (status, body) = authority.request(&path, Some(&authority.reviewer), json!({
            "source_id":authority.source,"snapshot_key":format!("property-http-{}",Uuid::new_v4()),
            "content_digest":digest,"schema_version":"synthetic.property.http.v1",
            "classification":"confidential","captured_at":Utc::now().to_rfc3339(),
            "record_counts":{},"manifest":manifest
        })).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "source snapshot HTTP {status}: {body}"
        );
        assert_eq!(body["snapshot"]["evidence_state"], "asserted");
        Uuid::parse_str(body["snapshot"]["id"].as_str().unwrap()).unwrap()
    }

    pub(super) fn query(&self, question: Value) -> Value {
        json!({"model":"company_os.property_evidence.v1","snapshot_id":self.snapshot,
            "building_key":self.evidence["documents"][0]["building_key"],"question":question})
    }

    pub(super) async fn compile(&self, query: Value) -> Value {
        let f = &self.authority;
        let (status, body) = f
            .request(
                &f.path("compile"),
                Some(&f.worker),
                json!({"source_id":f.source,"query":query}),
            )
            .await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "property compile HTTP {status}: {body}"
        );
        assert_eq!(body["status"], "draft");
        assert_eq!(body["candidate"]["required_execution_limit"], 500);
        assert!(body["candidate"]["model_digest"]
            .as_str()
            .unwrap()
            .starts_with("sha256:"));
        Fixture::assert_metadata_only(&body);
        body
    }

    pub(super) async fn refuse_compile(
        &self,
        query: Value,
        status_expected: StatusCode,
        code: &str,
    ) -> (StatusCode, Value) {
        let f = &self.authority;
        let before = f.refusals().await;
        let (status, body) = f
            .request(
                &f.path("compile"),
                Some(&f.worker),
                json!({"source_id":f.source,"query":query}),
            )
            .await;
        assert_eq!(
            status, status_expected,
            "property refusal HTTP {status}: {body}"
        );
        assert_eq!(body["code"], code, "{body}");
        f.assert_refusal_receipt(before, Some(code)).await;
        (status, body)
    }

    pub(super) fn execution_body(compiled: &Value, certificate: Option<Uuid>) -> Value {
        let candidate = &compiled["candidate"];
        let mut body = json!({"query_key":candidate["query_definition"]["query_key"],
            "query_version":candidate["query_definition"]["version"],"parameters":candidate["parameters"]});
        if let Some(id) = certificate {
            body["certificate_id"] = json!(id);
        }
        body
    }

    pub(super) async fn reconciliation(
        &self,
        compiled: &Value,
        expected: Value,
        observed: Value,
        snapshot: Uuid,
    ) -> super::fixture::ReconciliationRef {
        let candidate = &compiled["candidate"];
        let set = |rows: Value| {
            json!({"model_digest":candidate["model_digest"],
            "query_key":candidate["query_definition"]["query_key"],"query_version":candidate["query_definition"]["version"],
            "parameters":candidate["parameters"],"unit":"property_evidence_answer","rows":rows})
        };
        let case_key = format!("synthetic-property-gold-{}", Uuid::new_v4());
        for (sequence, kind) in [(1_i64, "opened"), (2_i64, "resolved")] {
            sqlx::query("INSERT INTO company_business_reconciliation_events(company_id,case_key,sequence,event_kind,source_snapshot_id,expected,observed,evidence,rationale,recorded_by) VALUES($1,$2,$3,$4,$5,$6,$7,'{\"synthetic_authority\":true,\"asserted\":true,\"not_verified\":true}','Independent hand oracle; source bytes are asserted, not verified.','synthetic-property-fixture')")
                .bind(self.authority.company).bind(&case_key).bind(sequence).bind(kind).bind(snapshot)
                .bind(set(expected.clone())).bind(set(observed.clone()))
                .execute(&self.authority.admin).await.unwrap();
        }
        super::fixture::ReconciliationRef {
            case_key,
            sequence: 2,
            snapshot_id: snapshot,
        }
    }

    pub(super) async fn certify(&self, compiled: &Value, gold: Value) -> Uuid {
        self.authority.meaning_approve(compiled).await;
        let evidence = self
            .reconciliation(compiled, gold.clone(), gold, self.snapshot)
            .await;
        self.authority.certify_evidence(compiled, &evidence).await
    }

    pub(super) async fn execute(
        &self,
        compiled: &Value,
        certificate: Option<Uuid>,
    ) -> (StatusCode, Value) {
        self.authority
            .request(
                &self.authority.path("query"),
                Some(&self.authority.worker),
                Self::execution_body(compiled, certificate),
            )
            .await
    }

    pub(super) async fn assert_answer(
        &self,
        compiled: &Value,
        certificate: Uuid,
        gold: &Value,
    ) -> (StatusCode, Value) {
        let (status, body) = self.execute(compiled, Some(certificate)).await;
        let query_status = status;
        assert_eq!(
            status,
            StatusCode::OK,
            "property query HTTP {status}: {body}"
        );
        let rows = body["rows"].as_array().unwrap();
        assert!(
            !rows.is_empty() && rows.len() <= 500,
            "bounded complete property answer required"
        );
        let actual: Vec<Value> = rows
            .iter()
            .map(|row| {
                let mut object = row.as_object().unwrap().clone();
                assert!(
                    object.remove("as_of").is_some(),
                    "source timestamp required"
                );
                Value::Object(object)
            })
            .collect();
        assert_eq!(
            json!(actual),
            *gold,
            "structured answer must equal the independent hand oracle"
        );
        assert_eq!(
            body["schema"],
            "hsm.company_os.governed_analytics.result.v2"
        );
        self.authority
            .assert_execution_receipt(&body, "validated")
            .await;
        let stored_certificate: Uuid = sqlx::query_scalar("SELECT certificate_id FROM company_analytics_query_execution_receipts WHERE company_id=$1 AND id=$2")
            .bind(self.authority.company)
            .bind(Uuid::parse_str(body["execution_receipt_id"].as_str().unwrap()).unwrap())
            .fetch_one(&self.authority.admin).await.unwrap();
        assert_eq!(stored_certificate, certificate);
        let contract_path = self
            .authority
            .review_path(compiled)
            .trim_end_matches("/review")
            .to_owned()
            + "/contract";
        let (status, contract) = self
            .authority
            .get(&contract_path, Some(&self.authority.worker))
            .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "property contract HTTP {status}: {contract}"
        );
        assert_eq!(
            contract["model_digest"],
            compiled["candidate"]["model_digest"]
        );
        assert!(contract["semantic_manifest"].is_object());
        Fixture::assert_metadata_only(&contract);
        (query_status, body)
    }
}
