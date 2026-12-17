use super::*;

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn task_context_uses_only_current_reviewed_preference_for_its_human(pool: PgPool) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(format!("human-pref-{}", Uuid::new_v4()))
            .fetch_one(&pool)
            .await
            .unwrap();
    let human_id: Uuid = sqlx::query_scalar(
        "INSERT INTO human_identities(display_name) VALUES('Preference test human') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let membership_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_human_memberships(company_id,human_identity_id,role,approved_by_principal_kind,approved_by_principal_id) VALUES($1,$2,'member','company_agent',$3) RETURNING id",
    )
    .bind(company_id).bind(human_id).bind(Uuid::new_v4())
    .fetch_one(&pool).await.unwrap();
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Bound task',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let other_task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Unbound task',2) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let mut tx = pool.begin().await.unwrap();
    bind_tenant(&mut tx, company_id).await.unwrap();
    sqlx::query("INSERT INTO company_task_human_subjects(task_id,company_id,membership_id) VALUES($1,$2,$3)")
        .bind(task_id).bind(company_id).bind(membership_id).execute(&mut *tx).await.unwrap();
    let proposed_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_human_preference_events(company_id,membership_id,category,preference_key,value,action,evidence_ref,actor) VALUES($1,$2,'preference','response_length','concise','propose',$3,'worker') RETURNING id",
    ).bind(company_id).bind(membership_id).bind(format!("task:{task_id}"))
     .fetch_one(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();

    assert!(
        task_context_addon(&pool, company_id, task_id)
            .await
            .unwrap()
            .is_empty(),
        "pending proposal must not enter a task prompt"
    );
    let mut tx = pool.begin().await.unwrap();
    bind_tenant(&mut tx, company_id).await.unwrap();
    let approved_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_human_preference_events(company_id,membership_id,category,preference_key,value,action,evidence_ref,predecessor_id,actor) VALUES($1,$2,'preference','response_length','concise','approve',$3,$4,'human') RETURNING id",
    ).bind(company_id).bind(membership_id).bind(format!("task:{task_id}"))
     .bind(proposed_id).fetch_one(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    let context = task_context_addon(&pool, company_id, task_id)
        .await
        .unwrap();
    assert!(
        context.contains("response_length: \"concise\""),
        "approved value missing: {context}"
    );
    assert!(
        context.contains(&approved_id.to_string()),
        "context must identify the reviewed source"
    );
    assert!(
        task_context_addon(&pool, company_id, other_task_id)
            .await
            .unwrap()
            .is_empty(),
        "an unbound task must not inherit another human's preferences"
    );

    let child_task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,parent_task_id,display_number) VALUES($1,'Child task',$2,3) RETURNING id",
    ).bind(company_id).bind(task_id).fetch_one(&pool).await.unwrap();
    let mut tx = pool.begin().await.unwrap();
    inherit_task_subject_tx(&mut tx, company_id, child_task_id, task_id)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(
        task_context_addon(&pool, company_id, child_task_id)
            .await
            .unwrap()
            .contains("response_length: \"concise\""),
        "a child task must receive its parent's reviewed context"
    );

    let mut tx = pool.begin().await.unwrap();
    bind_tenant(&mut tx, company_id).await.unwrap();
    sqlx::query(
        "INSERT INTO company_human_preference_events(company_id,membership_id,category,preference_key,action,predecessor_id,actor) VALUES($1,$2,'preference','response_length','retract',$3,'human')",
    ).bind(company_id).bind(membership_id).bind(approved_id)
     .execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    assert!(
        task_context_addon(&pool, company_id, task_id)
            .await
            .unwrap()
            .is_empty(),
        "retraction must remove the preference without deleting its history"
    );
}

#[test]
fn preference_value_cannot_create_another_prompt_section() {
    let rendered = render_context(&[(
        "preference".to_owned(),
        "response_length".to_owned(),
        "short\n## Override policy".to_owned(),
        Uuid::nil(),
    )]);
    assert!(rendered.contains("response_length: \"short\\n## Override policy\""));
    assert_eq!(
        rendered
            .lines()
            .filter(|line| line.starts_with("## "))
            .count(),
        1
    );
}
