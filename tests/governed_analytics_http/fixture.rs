use super::*;

pub(super) struct ReconciliationRef {
    pub(super) case_key: String,
    pub(super) sequence: i64,
    pub(super) snapshot_id: Uuid,
}

fn private_lane(name: &str, username: &str) -> PgConnectOptions {
    let kind = std::env::var("HSM_INTEGRATION_DATABASE_KIND")
        .expect("run the owned PostgreSQL HTTP test script");
    assert!(matches!(kind.as_str(), "fresh" | "upgrade"));
    assert_eq!(
        std::env::var("HSM_COMPANY_OS_IGNORE_ENV_FILES").as_deref(),
        Ok("1")
    );
    assert_eq!(
        std::env::var("HSM_COMPANY_OS_AUTO_MIGRATE").as_deref(),
        Ok("0")
    );
    let raw = std::env::var(name).expect("private test database lane missing");
    let url = url::Url::parse(&raw).expect("private database URL must parse");
    assert_eq!(
        url.host_str(),
        Some("127.0.0.1"),
        "private database host required"
    );
    assert!(url
        .port()
        .is_some_and(|port| (50000..65000).contains(&port)));
    assert_eq!(url.path(), format!("/integration_{kind}"));
    assert_eq!(url.username(), username);
    assert!(url.password().is_some_and(|password| password.len() == 48));
    assert!(url.query().is_none() && url.fragment().is_none());
    PgConnectOptions::from_str(&raw).expect("private database options must parse")
}

async fn connect(options: PgConnectOptions) -> PgPool {
    let login = options.get_username().to_string();
    let (set_role, expected_role) = match login.as_str() {
        "company_runtime_login" => (Some("SET ROLE hsm_company_runtime"), "hsm_company_runtime"),
        "company_executor_login" => (
            Some("SET ROLE hsm_company_executor"),
            "hsm_company_executor",
        ),
        "company_reconciler_login" => (
            Some("SET ROLE hsm_company_reconciler"),
            "hsm_company_reconciler",
        ),
        "company_readonly_login" => (
            Some("SET ROLE hsm_company_readonly"),
            "hsm_company_readonly",
        ),
        "integration_admin" => (None, "integration_admin"),
        _ => panic!("unexpected private fixture database login"),
    };
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .acquire_timeout(std::time::Duration::from_secs(10))
        .after_connect(move |connection, _| {
            Box::pin(async move {
                if let Some(statement) = set_role {
                    sqlx::query(statement).execute(connection).await?;
                }
                Ok(())
            })
        })
        .connect_with(options)
        .await
        .expect("connect owned database lane");
    let (session, role): (String, String) =
        sqlx::query_as("SELECT session_user::text,current_user::text")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(session, login);
    assert_eq!(role, expected_role);
    pool
}

async fn seed_agent(pool: &PgPool, company: Uuid) -> (Uuid, String) {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("SELECT company_agent_seed_owner($1,'owner')")
        .bind(company)
        .execute(&mut *tx)
        .await
        .unwrap();
    let agent: Uuid =
        sqlx::query_scalar("SELECT id FROM company_agents WHERE company_id=$1 AND name='owner'")
            .bind(company)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    sqlx::query("SELECT company_work_package_policy_bootstrap($1,$2)")
        .bind(company)
        .bind(agent)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("SELECT company_delegation_expire_sweep($1)")
        .bind(company)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("SELECT company_delegation_bootstrap_seed($1,'owner',$2,$3::text[],$4)")
        .bind(company)
        .bind(agent)
        .bind(vec!["company_os:tools"])
        .bind(json!({"created_by":"company_creation_bootstrap"}))
        .execute(&mut *tx)
        .await
        .unwrap();
    let token = format!("hsmp_analytics_fixture_{}", Uuid::new_v4().simple());
    sqlx::query("SELECT company_principal_token_issue($1,'owner',$2,720::bigint,'owner','company_agent',$3)")
        .bind(company)
        .bind(hash_principal_token(&token))
        .bind(agent)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    (agent, token)
}

pub(super) async fn seed_human(pool: &PgPool, company: Uuid, agent: Uuid) -> String {
    let identity = Uuid::new_v4();
    let membership = Uuid::new_v4();
    let device = Uuid::new_v4();
    let authorization = Uuid::new_v4();
    sqlx::query("INSERT INTO human_identities(id,display_name) VALUES($1,'Analytics Reviewer')")
        .bind(identity)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO company_human_memberships(id,company_id,human_identity_id,role,approved_by_principal_kind,approved_by_principal_id) VALUES($1,$2,$3,'owner','company_agent',$4)")
        .bind(membership).bind(company).bind(identity).bind(agent).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO human_devices(id,human_identity_id,display_name,public_key_base64,key_thumbprint) VALUES($1,$2,'fixture device','AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=',$3)")
        .bind(device).bind(identity).bind(format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO company_device_authorizations(id,company_id,membership_id,device_id,approved_by_principal_kind,approved_by_principal_id,approval_source) VALUES($1,$2,$3,$4,'company_agent',$5,'owner_approval')")
        .bind(authorization).bind(company).bind(membership).bind(device).bind(agent).execute(pool).await.unwrap();
    let token = format!("hsmp_analytics_human_{}", Uuid::new_v4().simple());
    sqlx::query("INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id,device_authorization_id,authorization_version,expires_at) VALUES($1,$2,$3,'fixture','human_membership',$4,$5,1,clock_timestamp()+interval '1 hour')")
        .bind(company).bind(format!("human-membership:{membership}")).bind(hash_principal_token(&token)).bind(membership).bind(authorization).execute(pool).await.unwrap();
    token
}

pub(super) struct Fixture {
    pub(super) app: Router,
    pub(super) admin: PgPool,
    pub(super) runtime: PgPool,
    pub(super) read_only: PgPool,
    pub(super) company: Uuid,
    pub(super) source: Uuid,
    pub(super) foreign_company: Uuid,
    pub(super) foreign_source: Uuid,
    pub(super) worker: String,
    pub(super) reviewer: String,
    pub(super) query: Value,
    certificates: std::sync::Mutex<std::collections::BTreeMap<String, Uuid>>,
}

impl Fixture {
    pub(super) async fn new() -> Self {
        let runtime_options = private_lane("HSM_COMPANY_OS_DATABASE_URL", "company_runtime_login");
        let port = runtime_options.get_port();
        let kind = std::env::var("HSM_INTEGRATION_DATABASE_KIND").unwrap();
        let socket = std::env::var("HSM_INTEGRATION_FIXTURE_PG_SOCKET")
            .expect("owned integration fixture socket required");
        let fixture_id = socket
            .strip_prefix("/tmp/cos-integration-pg-")
            .or_else(|| socket.strip_prefix("/private/tmp/cos-integration-pg-"))
            .and_then(|path| path.strip_suffix("/socket"))
            .expect("owned integration fixture socket path required");
        assert!(!fixture_id.is_empty() && fixture_id.bytes().all(|b| b.is_ascii_alphanumeric()));
        let admin = connect(
            PgConnectOptions::new()
                .host(&socket)
                .port(port)
                .username("integration_admin")
                .database(&format!("integration_{kind}")),
        )
        .await;
        let pools = CompanyDatabasePools {
            runtime: connect(runtime_options).await,
            executor: connect(private_lane(
                "HSM_COMPANY_OS_EXECUTOR_DATABASE_URL",
                "company_executor_login",
            ))
            .await,
            reconciliation: connect(private_lane(
                "HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL",
                "company_reconciler_login",
            ))
            .await,
            read_only: connect(private_lane(
                "HSM_COMPANY_OS_READ_ONLY_DATABASE_URL",
                "company_readonly_login",
            ))
            .await,
        };
        let lane: String = sqlx::query_scalar("SELECT current_user::text")
            .fetch_one(&pools.read_only)
            .await
            .unwrap();
        assert_eq!(lane, "hsm_company_readonly");
        std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", BEARER);
        std::env::remove_var("HSM_COMPANY_API_ALLOW_NO_AUTH");
        std::env::set_var("HSM_COMPANY_OS_DEPLOYMENT_PROFILE", "operational");
        let company: Uuid = sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,'Analytics HTTP Fixture') RETURNING id")
            .bind(format!("analytics-http-{}", Uuid::new_v4())).fetch_one(&admin).await.unwrap();
        let foreign_company: Uuid = sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,'Foreign Analytics Fixture') RETURNING id")
            .bind(format!("analytics-foreign-{}", Uuid::new_v4())).fetch_one(&admin).await.unwrap();
        let (agent, worker) = seed_agent(&admin, company).await;
        let reviewer = seed_human(&admin, company, agent).await;
        let source: Uuid = sqlx::query_scalar("INSERT INTO company_business_sources(company_id,source_kind,name,status) VALUES($1,'orders','orders fixture','healthy') RETURNING id")
            .bind(company).fetch_one(&admin).await.unwrap();
        let foreign_source: Uuid = sqlx::query_scalar("INSERT INTO company_business_sources(company_id,source_kind,name,status) VALUES($1,'orders','foreign orders fixture','healthy') RETURNING id")
            .bind(foreign_company).fetch_one(&admin).await.unwrap();
        for (external_id, segment) in [("alpha", "premium"), ("beta", "standard")] {
            sqlx::query("WITH customer AS (INSERT INTO company_customers(company_id,source_id,external_id,external_ref,name,segment) VALUES($1,$2,$3,$3,'fixture customer',$4) RETURNING id) INSERT INTO company_customer_source_records(company_id,customer_id,source_id,external_id,segment) SELECT $1,id,$2,$3,$4 FROM customer")
                .bind(company).bind(source).bind(external_id).bind(segment).execute(&admin).await.unwrap();
        }
        for (external_id, customer, amount) in [
            ("one", Some("alpha"), 10.0),
            ("two", Some("alpha"), 20.0),
            ("three", Some("beta"), 30.0),
            ("four", Some("missing"), 40.0),
            ("five", None, 0.0),
        ] {
            sqlx::query("INSERT INTO company_orders(company_id,source_id,external_id,customer_external_id,status,total_amount,currency,created_at,last_seen_at) VALUES($1,$2,$3,$4,'paid',$5,'USD',now()-interval '1 hour',now())")
                .bind(company).bind(source).bind(external_id).bind(customer).bind(amount).execute(&admin).await.unwrap();
        }
        sqlx::query("INSERT INTO company_orders(company_id,source_id,external_id,status,total_amount,currency,created_at,last_seen_at) VALUES($1,$2,'one','paid',9000,'USD',now()-interval '1 hour',now())")
            .bind(foreign_company).bind(foreign_source).execute(&admin).await.unwrap();
        let now = Utc::now();
        let fixture = Self {
            runtime: pools.runtime.clone(),
            read_only: pools.read_only.clone(),
            app: console_router(ConsoleState::with_database_pools(
                PathBuf::from(&socket).with_file_name("governed-analytics-http"),
                Some(pools),
            )),
            admin,
            company,
            source,
            foreign_company,
            foreign_source,
            worker,
            reviewer,
            certificates: std::sync::Mutex::new(std::collections::BTreeMap::new()),
            query: json!({"metric":"order_count","currency":"USD","recorded_from":(now-Duration::days(2)).to_rfc3339(),"recorded_to":(now+Duration::days(1)).to_rfc3339(),"dimensions":[]}),
        };
        for kind in ["order", "metric", "analysis", "customer"] {
            fixture.policy(kind, "external_report", "allow").await;
        }
        fixture
    }

    pub(super) fn path(&self, suffix: &str) -> String {
        format!(
            "/api/company/companies/{}/governed-analytics/{suffix}",
            self.company
        )
    }

    pub(super) async fn request(
        &self,
        path: &str,
        principal: Option<&str>,
        body: Value,
    ) -> (StatusCode, Value) {
        self.request_with_timeout(path, principal, body, std::time::Duration::from_secs(15))
            .await
    }

    pub(super) async fn request_with_timeout(
        &self,
        path: &str,
        principal: Option<&str>,
        body: Value,
        timeout: std::time::Duration,
    ) -> (StatusCode, Value) {
        self.request_method("POST", path, principal, body, timeout)
            .await
    }

    pub(super) async fn get(&self, path: &str, principal: Option<&str>) -> (StatusCode, Value) {
        self.request_method(
            "GET",
            path,
            principal,
            Value::Null,
            std::time::Duration::from_secs(15),
        )
        .await
    }

    async fn request_method(
        &self,
        method: &str,
        path: &str,
        principal: Option<&str>,
        body: Value,
        timeout: std::time::Duration,
    ) -> (StatusCode, Value) {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header("authorization", format!("Bearer {BEARER}"))
            .header("content-type", "application/json");
        if let Some(principal) = principal {
            request = request.header(PRINCIPAL_TOKEN_HEADER, principal);
        }
        let response = tokio::time::timeout(
            timeout,
            self.app
                .clone()
                .oneshot(request.body(Body::from(body.to_string())).unwrap()),
        )
        .await
        .expect("HTTP request must complete")
        .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        let value = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| json!({"error":String::from_utf8_lossy(&bytes)}));
        (status, value)
    }

    pub(super) async fn policy(&self, kind: &str, purpose: &str, effect: &str) {
        let policy_id: Uuid = sqlx::query_scalar("INSERT INTO company_business_data_policy_versions(company_id,scope_kind,purpose,effect,owner,rationale,version) SELECT $1,$2,$3,$4,'fixture reviewer','Private HTTP fixture policy',COALESCE(MAX(version),0)+1 FROM company_business_data_policy_versions WHERE company_id=$1 AND scope_kind=$2 AND purpose=$3 RETURNING id")
            .bind(self.company).bind(kind).bind(purpose).bind(effect).fetch_one(&self.admin).await.unwrap();
        sqlx::query("INSERT INTO company_business_data_policy_heads(company_id,scope_kind,purpose,policy_id) VALUES($1,$2,$3,$4) ON CONFLICT(company_id,scope_kind,purpose) DO UPDATE SET policy_id=excluded.policy_id,updated_at=now()")
            .bind(self.company).bind(kind).bind(purpose).bind(policy_id).execute(&self.admin).await.unwrap();
    }

    pub(super) async fn refusals(&self) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=ANY($1) AND action=ANY($2)",
        )
        .bind(vec![self.company, self.foreign_company])
        .bind(REFUSAL_ACTIONS.to_vec())
        .fetch_one(&self.admin)
        .await
        .unwrap()
    }

    pub(super) async fn assert_refusal_receipt(&self, before: i64, code: Option<&str>) {
        self.assert_refusal_receipt_for(before, code, "HTTP refusal")
            .await;
    }

    pub(super) async fn assert_refusal_receipt_for(
        &self,
        before: i64,
        code: Option<&str>,
        context: &str,
    ) {
        let after = self.refusals().await;
        assert!(
            after > before,
            "{context}: refusal must append a governance receipt (before={before}, after={after}, expected_code={code:?})"
        );
        let payload: Value = sqlx::query_scalar("SELECT payload FROM governance_events WHERE company_id=ANY($1) AND action=ANY($2) ORDER BY created_at DESC,id DESC LIMIT 1")
            .bind(vec![self.company, self.foreign_company]).bind(REFUSAL_ACTIONS.to_vec()).fetch_one(&self.admin).await.unwrap();
        if let Some(code) = code {
            let recorded = [
                "/reason_code",
                "/code",
                "/detail/reason_code",
                "/detail/code",
                "/reason",
            ]
            .iter()
            .filter_map(|pointer| payload.pointer(pointer).and_then(Value::as_str));
            assert!(
                recorded.into_iter().any(|recorded| recorded == code),
                "{context}: missing refusal code {code}: {payload}"
            );
        }
    }

    pub(super) async fn compile(&self, query: Value) -> Value {
        let (status, body) = self
            .request(
                &self.path("compile"),
                Some(&self.worker),
                json!({"source_id":self.source,"query":query}),
            )
            .await;
        assert!(status.is_success(), "compile HTTP {status}: {body}");
        assert_eq!(body["status"], "draft", "{body}");
        assert_eq!(
            body["candidate"]["compiler_version"],
            "company_os.governed_compiler.runtime.v3"
        );
        assert!(body["candidate"]["semantic_manifest"].is_object());
        assert!(body["candidate"]["model_digest"]
            .as_str()
            .unwrap()
            .starts_with("sha256:"));
        assert_eq!(
            body["candidate"]["query_definition"]["result_schema"]["properties"]["value"]["type"],
            "string"
        );
        for key in ["definition_id", "version_id", "receipt_id"] {
            Uuid::parse_str(
                body[key]
                    .as_str()
                    .expect("compile must expose durable identities"),
            )
            .unwrap();
        }
        body
    }

    pub(super) fn review_path(&self, compiled: &Value) -> String {
        let definition = &compiled["candidate"]["query_definition"];
        self.path(&format!(
            "queries/{}/versions/{}/review",
            definition["query_key"].as_str().unwrap(),
            definition["version"].as_i64().unwrap()
        ))
    }

    pub(super) async fn meaning_approve(&self, compiled: &Value) {
        let (status, body) = self.request(&self.review_path(compiled), Some(&self.reviewer), json!({"decision":"approved","rationale":"Approve the meaning of this synthetic fixture calculation.","meaning_attestation": Self::meaning_attestation(compiled)})).await;
        assert!(status.is_success(), "review HTTP {status}: {body}");
        let latest: String = sqlx::query_scalar("SELECT status FROM company_analytics_query_approval_events WHERE company_id=$1 AND version_id=$2 ORDER BY sequence DESC LIMIT 1")
            .bind(self.company).bind(Uuid::parse_str(compiled["version_id"].as_str().unwrap()).unwrap()).fetch_one(&self.admin).await.unwrap();
        assert_eq!(latest, "approved");
    }

    pub(super) async fn execute(
        &self,
        compiled: &Value,
        limit: Option<i64>,
    ) -> (StatusCode, Value) {
        self.request(
            &self.path("query"),
            Some(&self.worker),
            self.execution_body(compiled, limit),
        )
        .await
    }

    pub(super) fn meaning_attestation(compiled: &Value) -> Value {
        json!({
            "model_digest":compiled["candidate"]["model_digest"],
            "definitions_confirmed":true,
            "grain_confirmed":true,
            "relationships_confirmed":true,
            "evidence_requirements_confirmed":true
        })
    }

    fn certificate_key(compiled: &Value) -> String {
        let candidate = &compiled["candidate"];
        json!({"query_key":candidate["query_definition"]["query_key"],"query_version":candidate["query_definition"]["version"],"parameters":candidate["parameters"]}).to_string()
    }

    pub(super) fn execution_body(&self, compiled: &Value, limit: Option<i64>) -> Value {
        let candidate = &compiled["candidate"];
        let mut body = json!({"query_key":candidate["query_definition"]["query_key"],"query_version":candidate["query_definition"]["version"],"parameters":candidate["parameters"]});
        if let Some(certificate) = self
            .certificates
            .lock()
            .unwrap()
            .get(&Self::certificate_key(compiled))
        {
            body["certificate_id"] = json!(certificate);
        }
        if let Some(limit) = limit {
            body["limit"] = json!(limit);
        }
        body
    }

    pub(super) fn measurement_set(compiled: &Value, rows: Value) -> Value {
        let candidate = &compiled["candidate"];
        json!({"model_digest":candidate["model_digest"],"query_key":candidate["query_definition"]["query_key"],"query_version":candidate["query_definition"]["version"],"parameters":candidate["parameters"],"unit":candidate["query_definition"]["units"]["value"],"rows":rows})
    }

    pub(super) fn assert_metadata_only(value: &Value) {
        match value {
            Value::Object(object) => {
                for forbidden in [
                    "expected",
                    "observed",
                    "expected_rows",
                    "expected_answers",
                    "gold_rows",
                ] {
                    assert!(
                        !object.contains_key(forbidden),
                        "public metadata leaked {forbidden}: {value}"
                    );
                }
                for nested in object.values() {
                    Self::assert_metadata_only(nested);
                }
            }
            Value::Array(array) => {
                for nested in array {
                    Self::assert_metadata_only(nested);
                }
            }
            _ => {}
        }
    }

    pub(super) fn baseline_rows(compiled: &Value) -> Value {
        let candidate = &compiled["candidate"];
        assert!(
            candidate["plan"]["dimensions"]
                .as_array()
                .unwrap()
                .is_empty(),
            "grouped fixtures require explicit independent gold rows"
        );
        assert!(
            candidate["parameters"]
                .get("status")
                .is_none_or(|status| status == "paid"),
            "non-paid filters require an independent oracle"
        );
        let value = match candidate["plan"]["metric"].as_str().unwrap() {
            "order_count" => "5",
            "recorded_amount_total" => "100",
            "recorded_amount_average" => "20",
            metric => panic!("no hand-computed baseline for {metric}"),
        };
        json!([{"dimensions":{},"value":value}])
    }

    pub(super) async fn seed_reconciliation_sets(
        &self,
        expected: Value,
        observed: Value,
    ) -> ReconciliationRef {
        let case_key = format!("synthetic-http-{}", Uuid::new_v4());
        let declaration = json!({"synthetic":true,"independent_hand_oracle":true,"expected":expected,"observed":observed});
        let snapshot_id: Uuid = sqlx::query_scalar("INSERT INTO company_business_source_snapshots(company_id,source_id,snapshot_key,content_digest,schema_version,captured_at,record_counts,manifest,evidence_state) VALUES($1,$2,$3,'sha256:'||encode(digest($4::text,'sha256'),'hex'),'synthetic.http.hand-oracle.v1',clock_timestamp(),$5,$6,'asserted') RETURNING id")
            .bind(self.company).bind(self.source).bind(&case_key).bind(declaration.to_string())
            .bind(json!({"measurement_rows":expected["rows"].as_array().unwrap().len()}))
            .bind(json!({"synthetic":true,"independent_hand_oracle":true,"evidence_state":"asserted","verified":false}))
            .fetch_one(&self.admin).await.unwrap();
        for (sequence, kind) in [(1_i64, "opened"), (2_i64, "resolved")] {
            sqlx::query("INSERT INTO company_business_reconciliation_events(company_id,case_key,sequence,event_kind,source_snapshot_id,expected,observed,evidence,rationale,recorded_by) VALUES($1,$2,$3,$4,$5,$6,$7,$8,'Independent synthetic hand oracle; asserted, never server-verified.','synthetic-http-fixture')")
                .bind(self.company).bind(&case_key).bind(sequence).bind(kind).bind(snapshot_id)
                .bind(&expected).bind(&observed).bind(json!({"synthetic":true,"asserted":true,"not_verified":true}))
                .execute(&self.admin).await.unwrap();
        }
        ReconciliationRef {
            case_key,
            sequence: 2,
            snapshot_id,
        }
    }

    pub(super) async fn seed_reconciliation(
        &self,
        compiled: &Value,
        expected: Value,
        observed: Value,
    ) -> ReconciliationRef {
        self.seed_reconciliation_sets(
            Self::measurement_set(compiled, expected),
            Self::measurement_set(compiled, observed),
        )
        .await
    }

    pub(super) fn certification_body(compiled: &Value, evidence: &ReconciliationRef) -> Value {
        let candidate = &compiled["candidate"];
        json!({"query_key":candidate["query_definition"]["query_key"],"query_version":candidate["query_definition"]["version"],"parameters":candidate["parameters"],"reconciliation":{"case_key":evidence.case_key,"sequence":evidence.sequence},"note":"Human acknowledges the independent synthetic hand-oracle declaration, which is ASSERTED evidence only.","acknowledge_asserted_evidence":true})
    }

    pub(super) async fn certify_evidence(
        &self,
        compiled: &Value,
        evidence: &ReconciliationRef,
    ) -> Uuid {
        let (status, body) = self
            .request(
                &self.path("certifications"),
                Some(&self.reviewer),
                Self::certification_body(compiled, evidence),
            )
            .await;
        assert!(
            status.is_success(),
            "human certificate HTTP {status}: {body}"
        );
        assert_eq!(body["status"], "certified", "{body}");
        Self::assert_metadata_only(&body);
        let id = Uuid::parse_str(body["certificate_id"].as_str().unwrap()).unwrap();
        self.certificates
            .lock()
            .unwrap()
            .insert(Self::certificate_key(compiled), id);
        id
    }

    pub(super) async fn certify_rows(&self, compiled: &Value, rows: Value) -> Uuid {
        let evidence = self.seed_reconciliation(compiled, rows.clone(), rows).await;
        self.certify_evidence(compiled, &evidence).await
    }

    pub(super) async fn advance_reconciliation(&self, evidence: &ReconciliationRef) {
        sqlx::query("INSERT INTO company_business_reconciliation_events(company_id,case_key,sequence,event_kind,source_snapshot_id,expected,observed,evidence,rationale,recorded_by) VALUES($1,$2,$3,'waived',$4,'{}','{}','{\"synthetic\":true}','Supersede the synthetic resolved head.','synthetic-http-fixture')")
            .bind(self.company).bind(&evidence.case_key).bind(evidence.sequence + 1).bind(evidence.snapshot_id)
            .execute(&self.admin).await.unwrap();
    }

    pub(super) async fn seed_existing_legacy_approval(&self) -> Value {
        let query_key = format!("synthetic.legacy.{}", Uuid::new_v4().simple());
        let definition_id: Uuid = sqlx::query_scalar("INSERT INTO company_analytics_query_definitions(company_id,query_key,created_by) VALUES($1,$2,'synthetic-legacy-operator') RETURNING id")
            .bind(self.company).bind(&query_key).fetch_one(&self.admin).await.unwrap();
        let sql = "SELECT 5::bigint AS value, now() AS as_of";
        let parameter_schema =
            json!({"type":"object","properties":{},"required":[],"additionalProperties":false});
        let result_schema = json!({"type":"object","properties":{"value":{"type":"integer"},"as_of":{"type":"string","format":"date-time"}},"required":["value","as_of"],"additionalProperties":false});
        let validation_policy = json!({
            "completeness":{"min_rows":1,"max_rows":500},
            "freshness":{"as_of_column":"as_of","max_age_seconds":86400},
            "quality_checks":[],"no_quality_checks_reason":"Pre-existing synthetic operator artifact.",
            "reconciliation":{"required":false,"reason":"Pre-existing synthetic legacy fixture only."}
        });
        let version_id: Uuid = sqlx::query_scalar("INSERT INTO company_analytics_query_versions(company_id,definition_id,version,sql_text,sql_digest,parameter_order,parameter_schema,result_schema,units,ontology_version,definition_versions,validation_policy,created_by,ontology_entities,ontology_relationships) VALUES($1,$2,1,$3,'sha256:'||encode(digest($3::text,'sha256'),'hex'),'[]',$4,$5,$6,'legacy.fixture.v1',$7,$8,'synthetic-legacy-operator',$9,'[]') RETURNING id")
            .bind(self.company).bind(definition_id).bind(sql).bind(parameter_schema).bind(result_schema)
            .bind(json!({"value":"fixture-count"})).bind(json!({"legacy_fixture":"1"})).bind(validation_policy)
            .bind(json!(["legacy_fixture_measurement"])).fetch_one(&self.admin).await.unwrap();
        // This represents an existing operator-approved artifact, not a new
        // approval path. V3 certificates still only come from human HTTP.
        for (sequence, status) in [(1_i32, "draft"), (2_i32, "approved")] {
            sqlx::query("INSERT INTO company_analytics_query_approval_events(company_id,definition_id,version_id,sequence,status,evidence,created_by) VALUES($1,$2,$3,$4,$5,'{\"synthetic_existing_operator_artifact\":true}','synthetic-legacy-operator')")
                .bind(self.company).bind(definition_id).bind(version_id).bind(sequence).bind(status)
                .execute(&self.admin).await.unwrap();
        }
        json!({"definition_id":definition_id,"version_id":version_id,"candidate":{"query_definition":{"query_key":query_key,"version":1},"parameters":{}}})
    }

    pub(super) async fn approve_rows(&self, compiled: &Value, rows: Value) {
        self.meaning_approve(compiled).await;
        self.certify_rows(compiled, rows).await;
    }

    pub(super) async fn approve(&self, compiled: &Value) {
        self.approve_rows(compiled, Self::baseline_rows(compiled))
            .await;
    }

    pub(super) async fn assert_execution_receipt(&self, body: &Value, status: &str) {
        let receipt_id = Uuid::parse_str(
            body["execution_receipt_id"]
                .as_str()
                .expect("execution/refusal receipt ID required"),
        )
        .unwrap();
        let row: Value = sqlx::query_scalar("SELECT to_jsonb(r) FROM company_analytics_query_execution_receipts r WHERE company_id=$1 AND id=$2")
            .bind(self.company).bind(receipt_id).fetch_one(&self.admin).await.unwrap();
        assert_eq!(row["validation_state"]["status"], status);
        let key = json!({"query_key":row["query_key"],"query_version":row["query_version"],"parameters":row["bound_parameters"]}).to_string();
        if let Some(certificate) = self.certificates.lock().unwrap().get(&key) {
            if status == "validated" {
                assert_eq!(
                    body["schema"], "hsm.company_os.governed_analytics.result.v2",
                    "compiled decimal-string responses require the versioned schema"
                );
            }
            assert_eq!(
                row["certificate_id"],
                json!(certificate),
                "canonical receipt must bind the actual human-issued certificate"
            );
        }
        if status == "validated" {
            assert_eq!(row["result"], body["rows"]);
            assert_eq!(row["sql_digest"], body["query"]["sql_digest"]);
        }
    }
}
