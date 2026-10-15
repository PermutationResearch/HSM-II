use super::*;

#[expect(
    clippy::too_many_arguments,
    reason = "the fixture exposes every deterministic exploration input for integrity mutation tests"
)]
async fn exploration_header_result(
    pool: &PgPool,
    company_id: Uuid,
    decision_id: Uuid,
    slate_id: Uuid,
    selected_task_id: Uuid,
    other_task_id: Uuid,
    evaluated_at: chrono::DateTime<Utc>,
    selected_probability: &str,
    other_probability: &str,
    feature_mutation: Option<&str>,
    context_digest: &str,
    rng_seed: &str,
    rng_draw_override: Option<&str>,
) -> Result<(), String> {
    let exploration_id = Uuid::new_v4();
    let mut tx = pool.begin().await.unwrap();
    for (rank, task_id, selected, probability) in [
        (1_i16, selected_task_id, true, selected_probability),
        (2_i16, other_task_id, false, other_probability),
    ] {
        let mut feature_payload = json!({
            "schema":exploration::FEATURE_SCHEMA_VERSION,
            "task_id":task_id,
            "rank":rank,
            "agent_ref":null,
            "score":1,
            "score_components":[],
            "score_components_digest":"0".repeat(64),
            "required_skills":[],
            "matched_skills":[],
            "capability_fit":"not_required",
            "evidence_status":"not_linked",
            "evidence_snapshot_digest":null,
            "omissions":[
                "task_title",
                "advisory_context_payload",
                "bead_gate_payload",
                "bead_capacity_payload"
            ]
        });
        if feature_mutation == Some("drop_agent_ref") && rank == 1 {
            feature_payload
                .as_object_mut()
                .expect("feature object")
                .remove("agent_ref");
        }
        let feature_digest = format!(
            "{:x}",
            sha2::Sha256::digest(feature_payload.to_string().as_bytes())
        );
        let feature_canonical = feature_payload.to_string();
        sqlx::query(
            r#"INSERT INTO company_flywheel_exploration_propensities(
                   company_id,exploration_decision_id,slate_id,task_id,rank,selected,
                   propensity,feature_schema_version,feature_digest,feature_canonical,feature_payload)
               VALUES($1,$2,$3,$4,$5,$6,$7::numeric,$8,$9,$10,$11)"#,
        )
        .bind(company_id)
        .bind(exploration_id)
        .bind(slate_id)
        .bind(task_id)
        .bind(rank)
        .bind(selected)
        .bind(probability)
        .bind(exploration::FEATURE_SCHEMA_VERSION)
        .bind(feature_digest)
        .bind(feature_canonical)
        .bind(SqlxJson(feature_payload))
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    let policy_snapshot = json!({
        "schema":exploration::EXPLORATION_POLICY_VERSION,
        "feature_schema_version":exploration::FEATURE_SCHEMA_VERSION,
        "action_identity_version":exploration::ACTION_IDENTITY_VERSION,
        "mode":"randomized_shadow"
    });
    let policy_digest = exploration::policy_hash(&policy_snapshot);
    let candidates = [selected_task_id, other_task_id];
    let expected_rng_draw = exploration::rng_draw_for_evidence(
        company_id,
        selected_task_id,
        &candidates,
        context_digest,
        &policy_digest,
        rng_seed,
    )
    .expect("test RNG evidence must be canonical");
    let rng_draw = rng_draw_override.unwrap_or(&expected_rng_draw);
    let result = sqlx::query(
        r#"INSERT INTO company_flywheel_exploration_decisions(
               id,company_id,selection_decision_id,slate_id,chosen_task_id,chosen_rank,
               policy_version,feature_schema_version,action_identity_version,
               policy_snapshot,policy_canonical,policy_hash,context_digest,assignment_mode,fallback_reason,
               rng_algorithm,rng_seed,rng_draw,decision_time,expires_at,operator_response,
               eligible_candidate_count,returned_candidate_count,truncated,truncation_rule)
           VALUES($1,$2,$3,$4,$5,1,$6,$7,$8,$9,$10,$11,$12,'randomized_shadow',NULL,
                  'sha256-counter-v1',$13,$14::numeric,$15,$15+interval '1 hour',
                  'not_requested_shadow_only',2,2,false,'{"kind":"complete_eligible_slate"}')"#,
    )
    .bind(exploration_id)
    .bind(company_id)
    .bind(decision_id)
    .bind(slate_id)
    .bind(selected_task_id)
    .bind(exploration::EXPLORATION_POLICY_VERSION)
    .bind(exploration::FEATURE_SCHEMA_VERSION)
    .bind(exploration::ACTION_IDENTITY_VERSION)
    .bind(SqlxJson(policy_snapshot.clone()))
    .bind(policy_snapshot.to_string())
    .bind(policy_digest)
    .bind(context_digest)
    .bind(rng_seed)
    .bind(rng_draw)
    .bind(evaluated_at)
    .execute(&mut *tx)
    .await;
    match result {
        Ok(_) => tx.commit().await.map_err(|error| error.to_string()),
        Err(error) => {
            tx.rollback().await.unwrap();
            Err(error.to_string())
        }
    }
}

async fn rejected_exploration_header(
    pool: &PgPool,
    company_id: Uuid,
    decision_id: Uuid,
    slate_id: Uuid,
    selected_task_id: Uuid,
    other_task_id: Uuid,
    evaluated_at: chrono::DateTime<Utc>,
    selected_probability: &str,
    other_probability: &str,
) -> String {
    exploration_header_result(
        pool,
        company_id,
        decision_id,
        slate_id,
        selected_task_id,
        other_task_id,
        evaluated_at,
        selected_probability,
        other_probability,
        None,
        &fixture_context_digest(),
        &"d".repeat(64),
        None,
    )
    .await
    .expect_err("invalid propensity evidence must fail closed")
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn exploration_header_rejects_malformed_normalization_and_zero_selected_support(
    pool: PgPool,
) {
    let (company_id, selected_task_id, other_task_id, decision_id) =
        selection_fixture(&pool, "flywheel-exploration-invalid").await;
    let slate_id = Uuid::new_v4();
    let evaluated_at = Utc::now();
    let mut tx = pool.begin().await.unwrap();
    for (rank, task_id, selected) in [
        (1_i16, selected_task_id, true),
        (2_i16, other_task_id, false),
    ] {
        sqlx::query(
            r#"INSERT INTO company_flywheel_selection_slate_candidates(
                   company_id,slate_id,task_id,rank,selected,score,score_components,
                   score_components_digest,required_skills,matched_skills,capability_fit,
                   evidence_status,selector_version,evaluated_at)
               VALUES($1,$2,$3,$4,$5,1,'[]',$6,'[]','[]','not_required','not_linked',$7,$8)"#,
        )
        .bind(company_id)
        .bind(slate_id)
        .bind(task_id)
        .bind(rank)
        .bind(selected)
        .bind("0".repeat(64))
        .bind(SELECTOR_VERSION)
        .bind(evaluated_at)
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    sqlx::query(
        r#"INSERT INTO company_flywheel_selection_slates(
               id,company_id,decision_id,selected_task_id,selected_rank,selector_version,
               evaluated_at,eligible_candidate_count,returned_candidate_count)
           VALUES($1,$2,$3,$4,1,$5,$6,2,2)"#,
    )
    .bind(slate_id)
    .bind(company_id)
    .bind(decision_id)
    .bind(selected_task_id)
    .bind(SELECTOR_VERSION)
    .bind(evaluated_at)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let malformed = rejected_exploration_header(
        &pool,
        company_id,
        decision_id,
        slate_id,
        selected_task_id,
        other_task_id,
        evaluated_at,
        "0.900000000000000000",
        "0.200000000000000000",
    )
    .await;
    assert!(
        malformed.contains("invalid or incomplete exploration propensity evidence"),
        "{malformed}"
    );
    let zero_support = rejected_exploration_header(
        &pool,
        company_id,
        decision_id,
        slate_id,
        selected_task_id,
        other_task_id,
        evaluated_at,
        "0.000000000000000000",
        "1.000000000000000000",
    )
    .await;
    assert!(
        zero_support.contains("invalid or incomplete exploration propensity evidence"),
        "{zero_support}"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn temporary_relation_cannot_hide_a_sealed_public_slate(pool: PgPool) {
    let (company_id, selected_task_id, other_task_id, decision_id) =
        selection_fixture(&pool, "flywheel-slate-temp-seal").await;
    let slate_id = Uuid::new_v4();
    let evaluated_at = Utc::now();
    let mut setup = pool.begin().await.unwrap();
    sqlx::query(
        r#"INSERT INTO public.company_flywheel_selection_slate_candidates(
               company_id,slate_id,task_id,rank,selected,score,score_components,
               score_components_digest,required_skills,matched_skills,capability_fit,
               evidence_status,selector_version,evaluated_at)
           VALUES($1,$2,$3,1,true,1,'[]',$4,'[]','[]','not_required','not_linked',$5,$6)"#,
    )
    .bind(company_id)
    .bind(slate_id)
    .bind(selected_task_id)
    .bind("0".repeat(64))
    .bind(SELECTOR_VERSION)
    .bind(evaluated_at)
    .execute(&mut *setup)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO public.company_flywheel_selection_slates(
               id,company_id,decision_id,selected_task_id,selected_rank,selector_version,
               evaluated_at,eligible_candidate_count,returned_candidate_count)
           VALUES($1,$2,$3,$4,1,$5,$6,1,1)"#,
    )
    .bind(slate_id)
    .bind(company_id)
    .bind(decision_id)
    .bind(selected_task_id)
    .bind(SELECTOR_VERSION)
    .bind(evaluated_at)
    .execute(&mut *setup)
    .await
    .unwrap();
    setup.commit().await.unwrap();

    let mut attack = pool.begin().await.unwrap();
    sqlx::query(
        "CREATE TEMP TABLE company_flywheel_selection_slates (LIKE public.company_flywheel_selection_slates INCLUDING ALL) ON COMMIT DROP",
    )
    .execute(&mut *attack)
    .await
    .unwrap();
    sqlx::query("SET LOCAL search_path = pg_temp, public")
        .execute(&mut *attack)
        .await
        .unwrap();
    let late = sqlx::query(
        r#"INSERT INTO public.company_flywheel_selection_slate_candidates(
               company_id,slate_id,task_id,rank,selected,score,score_components,
               score_components_digest,required_skills,matched_skills,capability_fit,
               evidence_status,selector_version,evaluated_at)
           VALUES($1,$2,$3,2,false,0,'[]',$4,'[]','[]','not_required','not_linked',$5,$6)"#,
    )
    .bind(company_id)
    .bind(slate_id)
    .bind(other_task_id)
    .bind("0".repeat(64))
    .bind(SELECTOR_VERSION)
    .bind(evaluated_at)
    .execute(&mut *attack)
    .await;
    assert!(
        late.is_err(),
        "a TEMP slate must not unseal the public slate"
    );
    attack.rollback().await.unwrap();
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn temporary_candidates_cannot_forge_a_public_slate_header(pool: PgPool) {
    let (company_id, selected_task_id, _other_task_id, decision_id) =
        selection_fixture(&pool, "flywheel-slate-temp-candidates").await;
    let slate_id = Uuid::new_v4();
    let evaluated_at = Utc::now();
    let mut attack = pool.begin().await.unwrap();
    sqlx::query(
        "CREATE TEMP TABLE company_flywheel_selection_slate_candidates (LIKE public.company_flywheel_selection_slate_candidates INCLUDING ALL) ON COMMIT DROP",
    )
    .execute(&mut *attack)
    .await
    .unwrap();
    sqlx::query("SET LOCAL search_path = pg_temp, public")
        .execute(&mut *attack)
        .await
        .unwrap();
    sqlx::query(
        r#"INSERT INTO pg_temp.company_flywheel_selection_slate_candidates(
               company_id,slate_id,task_id,rank,selected,score,score_components,
               score_components_digest,required_skills,matched_skills,capability_fit,
               evidence_status,selector_version,evaluated_at)
           VALUES($1,$2,$3,1,true,1,'[]',$4,'[]','[]','not_required','not_linked',$5,$6)"#,
    )
    .bind(company_id)
    .bind(slate_id)
    .bind(selected_task_id)
    .bind("0".repeat(64))
    .bind(SELECTOR_VERSION)
    .bind(evaluated_at)
    .execute(&mut *attack)
    .await
    .unwrap();
    let forged = sqlx::query(
        r#"INSERT INTO public.company_flywheel_selection_slates(
               id,company_id,decision_id,selected_task_id,selected_rank,selector_version,
               evaluated_at,eligible_candidate_count,returned_candidate_count)
           VALUES($1,$2,$3,$4,1,$5,$6,1,1)"#,
    )
    .bind(slate_id)
    .bind(company_id)
    .bind(decision_id)
    .bind(selected_task_id)
    .bind(SELECTOR_VERSION)
    .bind(evaluated_at)
    .execute(&mut *attack)
    .await;
    assert!(
        forged.is_err(),
        "TEMP candidates must not satisfy the public slate seal"
    );
    attack.rollback().await.unwrap();
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn exploration_header_rejects_incomplete_feature_and_unbound_context(pool: PgPool) {
    let (company_id, selected_task_id, other_task_id, decision_id) =
        selection_fixture(&pool, "flywheel-exploration-feature-context").await;
    let slate_id = Uuid::new_v4();
    let evaluated_at = Utc::now();
    let mut tx = pool.begin().await.unwrap();
    for (rank, task_id, selected) in [
        (1_i16, selected_task_id, true),
        (2_i16, other_task_id, false),
    ] {
        sqlx::query(
            r#"INSERT INTO public.company_flywheel_selection_slate_candidates(
                   company_id,slate_id,task_id,rank,selected,score,score_components,
                   score_components_digest,required_skills,matched_skills,capability_fit,
                   evidence_status,selector_version,evaluated_at)
               VALUES($1,$2,$3,$4,$5,1,'[]',$6,'[]','[]','not_required','not_linked',$7,$8)"#,
        )
        .bind(company_id)
        .bind(slate_id)
        .bind(task_id)
        .bind(rank)
        .bind(selected)
        .bind("0".repeat(64))
        .bind(SELECTOR_VERSION)
        .bind(evaluated_at)
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    sqlx::query(
        r#"INSERT INTO public.company_flywheel_selection_slates(
               id,company_id,decision_id,selected_task_id,selected_rank,selector_version,
               evaluated_at,eligible_candidate_count,returned_candidate_count)
           VALUES($1,$2,$3,$4,1,$5,$6,2,2)"#,
    )
    .bind(slate_id)
    .bind(company_id)
    .bind(decision_id)
    .bind(selected_task_id)
    .bind(SELECTOR_VERSION)
    .bind(evaluated_at)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let incomplete = exploration_header_result(
        &pool,
        company_id,
        decision_id,
        slate_id,
        selected_task_id,
        other_task_id,
        evaluated_at,
        "1.000000000000000000",
        "0.000000000000000000",
        Some("drop_agent_ref"),
        &fixture_context_digest(),
        &"d".repeat(64),
        None,
    )
    .await
    .expect_err("incomplete feature evidence must fail closed");
    assert!(
        incomplete.contains("invalid or incomplete exploration propensity evidence"),
        "{incomplete}"
    );

    let context_mismatch = exploration_header_result(
        &pool,
        company_id,
        decision_id,
        slate_id,
        selected_task_id,
        other_task_id,
        evaluated_at,
        "1.000000000000000000",
        "0.000000000000000000",
        None,
        &"e".repeat(64),
        &"d".repeat(64),
        None,
    )
    .await
    .expect_err("mismatched context evidence must fail closed");
    assert!(
        context_mismatch.contains("exploration context does not match"),
        "{context_mismatch}"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn randomized_exploration_recomputes_bound_draw_and_selected_bucket(pool: PgPool) {
    let (company_id, selected_task_id, other_task_id, decision_id) =
        selection_fixture(&pool, "flywheel-exploration-rng-binding").await;
    let slate_id = Uuid::new_v4();
    let evaluated_at = Utc::now();
    let mut tx = pool.begin().await.unwrap();
    for (rank, task_id, selected) in [
        (1_i16, selected_task_id, true),
        (2_i16, other_task_id, false),
    ] {
        sqlx::query(
            r#"INSERT INTO public.company_flywheel_selection_slate_candidates(
                   company_id,slate_id,task_id,rank,selected,score,score_components,
                   score_components_digest,required_skills,matched_skills,capability_fit,
                   evidence_status,selector_version,evaluated_at)
               VALUES($1,$2,$3,$4,$5,1,'[]',$6,'[]','[]','not_required','not_linked',$7,$8)"#,
        )
        .bind(company_id)
        .bind(slate_id)
        .bind(task_id)
        .bind(rank)
        .bind(selected)
        .bind("0".repeat(64))
        .bind(SELECTOR_VERSION)
        .bind(evaluated_at)
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    sqlx::query(
        r#"INSERT INTO public.company_flywheel_selection_slates(
               id,company_id,decision_id,selected_task_id,selected_rank,selector_version,
               evaluated_at,eligible_candidate_count,returned_candidate_count)
           VALUES($1,$2,$3,$4,1,$5,$6,2,2)"#,
    )
    .bind(slate_id)
    .bind(company_id)
    .bind(decision_id)
    .bind(selected_task_id)
    .bind(SELECTOR_VERSION)
    .bind(evaluated_at)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let context_digest = fixture_context_digest();
    let seed = "d".repeat(64);
    let policy = json!({
        "schema":exploration::EXPLORATION_POLICY_VERSION,
        "feature_schema_version":exploration::FEATURE_SCHEMA_VERSION,
        "action_identity_version":exploration::ACTION_IDENTITY_VERSION,
        "mode":"randomized_shadow"
    });
    let expected = exploration::rng_draw_for_evidence(
        company_id,
        selected_task_id,
        &[selected_task_id, other_task_id],
        &context_digest,
        &exploration::policy_hash(&policy),
        &seed,
    )
    .unwrap();
    let contradictory = if expected == "0.000000000000000000" {
        "0.000000000000000001"
    } else {
        "0.000000000000000000"
    };
    let draw_error = exploration_header_result(
        &pool,
        company_id,
        decision_id,
        slate_id,
        selected_task_id,
        other_task_id,
        evaluated_at,
        "1.000000000000000000",
        "0.000000000000000000",
        None,
        &context_digest,
        &seed,
        Some(contradictory),
    )
    .await
    .expect_err("a contradictory seed/draw pair must fail closed");
    assert!(
        draw_error.contains("draw is not reproducible"),
        "{draw_error}"
    );

    let bucket_seed = (0..16)
        .map(|digit| format!("{digit:x}").repeat(64))
        .find(|candidate_seed| {
            exploration::rng_draw_for_evidence(
                company_id,
                selected_task_id,
                &[selected_task_id, other_task_id],
                &context_digest,
                &exploration::policy_hash(&policy),
                candidate_seed,
            )
            .and_then(|draw| draw.parse::<f64>().ok())
            .is_some_and(|draw| draw >= 0.1)
        })
        .expect("a deterministic seed must land outside the first 0.1 bucket");
    let bucket_error = exploration_header_result(
        &pool,
        company_id,
        decision_id,
        slate_id,
        selected_task_id,
        other_task_id,
        evaluated_at,
        "0.100000000000000000",
        "0.900000000000000000",
        None,
        &context_digest,
        &bucket_seed,
        None,
    )
    .await
    .expect_err("the draw must select the persisted chosen task");
    assert!(
        bucket_error.contains("draw does not select chosen task"),
        "{bucket_error}"
    );

    exploration_header_result(
        &pool,
        company_id,
        decision_id,
        slate_id,
        selected_task_id,
        other_task_id,
        evaluated_at,
        "1.000000000000000000",
        "0.000000000000000000",
        None,
        &context_digest,
        &seed,
        None,
    )
    .await
    .expect("the exact Rust/SQL bound draw must persist");
}
