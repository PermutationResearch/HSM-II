use super::*;
use sqlx::PgPool;

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn approved_query_preserves_typed_postgres_values(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) \
         VALUES('governed-typed-query','Governed typed query') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("create company");

    sqlx::query(
        r#"CREATE TABLE analytics_typed_probe (
               company_id uuid NOT NULL,
               id uuid NOT NULL,
               quantity integer NOT NULL,
               amount numeric(12,2) NOT NULL,
               is_active boolean NOT NULL,
               created_at timestamptz NOT NULL,
               tags text[] NOT NULL,
               meta jsonb NOT NULL
           )"#,
    )
    .execute(&pool)
    .await
    .expect("create typed probe table");

    let row_id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO analytics_typed_probe
               (company_id,id,quantity,amount,is_active,created_at,tags,meta)
           VALUES($1,$2,7,12.50,true,'2026-01-02T03:04:05Z',
                  ARRAY['a','b'],'{"k":"v"}'::jsonb)"#,
    )
    .bind(company_id)
    .bind(row_id)
    .execute(&pool)
    .await
    .expect("insert typed probe row");

    let bootstrap =
        super::super::work_package_api::bootstrap_owner_principal(&pool, company_id, true)
            .await
            .expect("bootstrap analytics owner");
    let mut headers = HeaderMap::new();
    headers.insert(
        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
        bootstrap["principal_token"]
            .as_str()
            .expect("show-once owner token")
            .parse()
            .expect("principal token header"),
    );
    let admission = super::super::http_api::VerifiedMutationAdmission {
        company_id,
        actor: "owner".to_string(),
        platform_authority: false,
    };

    let sql_text = r#"SELECT id, quantity, amount, is_active, created_at, tags, meta
                       FROM analytics_typed_probe
                      WHERE company_id = app_current_company_id()"#;
    let definition_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_analytics_query_definitions
               (company_id,query_key,created_by)
           VALUES($1,'typed-probe','owner') RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("insert approved-query definition");
    let version_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_analytics_query_versions
               (company_id,definition_id,version,sql_text,sql_digest,
                parameter_order,parameter_schema,result_schema,units,
                ontology_version,ontology_entities,ontology_relationships,
                definition_versions,validation_policy,created_by)
           VALUES($1,$2,1,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,'owner')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(definition_id)
    .bind(sql_text)
    .bind(digest_bytes(sql_text.as_bytes()))
    .bind(SqlxJson(json!([])))
    .bind(SqlxJson(json!({
        "type": "object",
        "additionalProperties": false,
        "required": [],
        "properties": {},
    })))
    .bind(SqlxJson(json!({
        "type": "object",
        "additionalProperties": false,
        "required": [
            "id", "quantity", "amount", "is_active", "created_at", "tags", "meta"
        ],
        "properties": {
            "id": {"type": "string"},
            "quantity": {"type": "integer"},
            "amount": {"type": "number"},
            "is_active": {"type": "boolean"},
            "created_at": {"type": "string"},
            "tags": {"type": "array"},
            "meta": {"type": "object"},
        },
    })))
    .bind(SqlxJson(json!({
        "quantity": "count",
        "amount": "usd",
    })))
    .bind("typed-probe.v1")
    .bind(SqlxJson(json!(["analytics_typed_probe"])))
    .bind(SqlxJson(json!([])))
    .bind(SqlxJson(json!({"analytics_typed_probe": "v1"})))
    .bind(SqlxJson(json!({
        "completeness": {"min_rows": 1, "max_rows": 1},
        "freshness": {
            "as_of_column": "created_at",
            "max_age_seconds": 3_155_760_000_i64,
        },
        "quality_checks": [],
        "no_quality_checks_reason": "isolated deterministic fixture row",
        "reconciliation": {
            "required": false,
            "reason": "single deterministic fixture row",
        },
    })))
    .fetch_one(&pool)
    .await
    .expect("insert approved-query version");

    for (status, evidence) in [
        ("draft", json!({"source": "test fixture"})),
        (
            "approved",
            json!({
                "review": "typed projection regression",
                "approved_for": "test execution",
            }),
        ),
    ] {
        sqlx::query(
            r#"INSERT INTO company_analytics_query_approval_events
                   (company_id,definition_id,version_id,status,evidence,created_by)
               VALUES($1,$2,$3,$4,$5,'owner')"#,
        )
        .bind(company_id)
        .bind(definition_id)
        .bind(version_id)
        .bind(status)
        .bind(SqlxJson(evidence))
        .execute(&pool)
        .await
        .expect("append query approval transition");
    }

    let request_id = Uuid::new_v4();
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-governed-typed-query"),
        Some(pool.clone()),
    );
    let (status, Json(response)) = execute_approved_query(
        State(state),
        Path(company_id),
        headers,
        Extension(admission),
        Ok(Json(ApprovedQueryBody {
            query_key: "typed-probe".to_string(),
            query_version: 1,
            parameters: json!({}),
            limit: Some(1),
            request_id: Some(request_id),
            trace_id: None,
            certificate_id: None,
        })),
    )
    .await
    .expect("approved query should execute");

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        response["schema"],
        json!("hsm.company_os.governed_analytics.result.v1")
    );
    assert_eq!(response["request_id"], json!(request_id));
    assert_eq!(response["query"]["key"], json!("typed-probe"));
    assert_eq!(response["query"]["version"], json!(1));
    assert_eq!(response["row_count"], json!(1));
    assert_eq!(response["validation"]["status"], json!("validated"));

    let row = &response["rows"][0];
    assert_eq!(row["id"], json!(row_id.to_string()));
    assert_eq!(row["quantity"], json!(7));
    assert_eq!(row["amount"].as_f64(), Some(12.5));
    assert_eq!(row["is_active"], json!(true));
    assert_eq!(row["created_at"], json!("2026-01-02T03:04:05+00:00"));
    assert_eq!(row["tags"], json!(["a", "b"]));
    assert_eq!(row["meta"], json!({"k": "v"}));
    assert!(
        row.as_object()
            .expect("result row is an object")
            .values()
            .all(|value| !value.is_null()),
        "typed values must not collapse to JSON null: {row}"
    );

    let receipt: (String, SqlxJson<Value>) = sqlx::query_as(
        r#"SELECT principal,result
             FROM company_analytics_query_execution_receipts
            WHERE company_id=$1 AND request_id=$2"#,
    )
    .bind(company_id)
    .bind(request_id)
    .fetch_one(&pool)
    .await
    .expect("canonical analytics execution receipt");
    assert_eq!(receipt.0, "owner");
    assert_eq!(receipt.1 .0, response["rows"]);
}

/// The read-only role keeps `statement_timeout` disabled, so the deadline must
/// already be in force when the transaction is handed to admission: the
/// registry, policy and certification reads run before the approved query and
/// would otherwise wait on a lock indefinitely.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn analytics_transaction_is_bounded_before_its_first_admission_read(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) \
         VALUES('governed-deadline','Governed deadline') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("create company");

    let mut tx = begin_bounded_read_only_transaction(&pool, company_id)
        .await
        .expect("begin bounded read-only transaction");
    let deadline: String = sqlx::query_scalar("SHOW statement_timeout")
        .fetch_one(&mut *tx)
        .await
        .expect("read transaction deadline");
    assert_eq!(
        deadline,
        format!("{QUERY_TIMEOUT_SECS}s"),
        "admission reads must run under the analytics deadline"
    );
    let read_only: String = sqlx::query_scalar("SHOW transaction_read_only")
        .fetch_one(&mut *tx)
        .await
        .expect("read transaction mode");
    assert_eq!(
        read_only, "on",
        "the deadline must not replace read-only mode"
    );
}
