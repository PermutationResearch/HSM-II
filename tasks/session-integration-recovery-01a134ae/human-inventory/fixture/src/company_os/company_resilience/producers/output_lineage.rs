//! Derives per-output resource/value lineage from authoritative owner ledgers.
//!
//! The reconciler only appends analytical links.  Source ledgers remain
//! authoritative and the resulting rows create no execution authority.

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{types::Json as SqlxJson, FromRow, PgPool, Postgres, Transaction};
use uuid::Uuid;

const PRODUCER: &str = "company_resilience_output_lineage_reconciler";

#[derive(Debug, FromRow)]
struct OutputCandidate {
    frame_id: Uuid,
    workflow_run_id: Uuid,
    effective_run_id: Uuid,
    task_id: Uuid,
    output_ref: String,
    raw_output_ref: SqlxJson<Value>,
    output_digest: Option<String>,
    evidence_as_of: DateTime<Utc>,
    run_started_at: DateTime<Utc>,
    run_finished_at: DateTime<Utc>,
    company_agent_id: Option<Uuid>,
    run_meta: SqlxJson<Value>,
}

async fn insert_resource(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    output_attribution_id: Uuid,
    kind: &str,
    resource_ref: &str,
    quantity: Option<f64>,
    unit: Option<&str>,
    evidence_ref: &str,
    details: Value,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"INSERT INTO company_output_resource_attributions(
             company_id,output_attribution_id,resource_kind,resource_ref,
             quantity,unit,evidence_ref,details
           ) VALUES($1,$2,$3,$4,$5,$6,$7,$8)
           ON CONFLICT(company_id,output_attribution_id,resource_kind,resource_ref,evidence_ref)
           DO NOTHING"#,
    )
    .bind(company_id)
    .bind(output_attribution_id)
    .bind(kind)
    .bind(resource_ref)
    .bind(quantity)
    .bind(unit)
    .bind(evidence_ref)
    .bind(SqlxJson(details))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

fn text_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

async fn attach_run_identity(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    output_id: Uuid,
    candidate: &OutputCandidate,
) -> Result<(), sqlx::Error> {
    let run_evidence = format!("agent_runs_stored:{}", candidate.effective_run_id);
    if let Some(agent_id) = candidate.company_agent_id {
        insert_resource(
            tx,
            company_id,
            output_id,
            "agent",
            &agent_id.to_string(),
            None,
            None,
            &run_evidence,
            json!({"binding":"exact_run_company_agent_id"}),
        )
        .await?;
    }
    for (kind, key) in [("provider", "provider"), ("model", "model")] {
        if let Some(resource_ref) = text_field(&candidate.run_meta.0, key) {
            insert_resource(
                tx,
                company_id,
                output_id,
                kind,
                resource_ref,
                None,
                None,
                &run_evidence,
                json!({"binding":"immutable_terminal_run_metadata"}),
            )
            .await?;
        }
    }
    let elapsed = candidate
        .run_finished_at
        .signed_duration_since(candidate.run_started_at)
        .num_milliseconds();
    if elapsed >= 0 {
        insert_resource(
            tx,
            company_id,
            output_id,
            "time",
            "effective_run_wall_clock",
            Some(elapsed as f64 / 1_000.0),
            Some("seconds"),
            &run_evidence,
            json!({"startedAt":candidate.run_started_at,"finishedAt":candidate.run_finished_at}),
        )
        .await?;
    }
    Ok(())
}

async fn attach_trace_context(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    output_id: Uuid,
    run_id: Uuid,
) -> Result<(), sqlx::Error> {
    let trace: Option<(Uuid, SqlxJson<Value>, Option<String>)> = sqlx::query_as(
        r#"SELECT id,context_snapshot,skill_snapshot_slug
             FROM agent_run_traces
            WHERE company_id=$1 AND run_id=$2
              AND outcome <> 'settlement_pending'
              AND trace_complete
            ORDER BY created_at DESC,id DESC
            LIMIT 1"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((trace_id, context, snapshot_skill)) = trace else {
        return Ok(());
    };
    let evidence_ref = format!("agent_run_traces:{trace_id}");
    let mut skills = BTreeSet::new();
    if let Some(skill) = snapshot_skill
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        skills.insert(skill.to_string());
    }
    if let Some(slugs) = context.0.get("skill_slugs").and_then(Value::as_array) {
        for slug in slugs
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|slug| !slug.is_empty())
        {
            skills.insert(slug.to_string());
        }
    }
    for skill in skills {
        insert_resource(
            tx,
            company_id,
            output_id,
            "skill",
            &skill,
            None,
            None,
            &evidence_ref,
            json!({"binding":"captured_run_context"}),
        )
        .await?;
    }
    if context
        .0
        .get("has_memories")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        insert_resource(
            tx,
            company_id,
            output_id,
            "memory",
            "captured_run_context",
            None,
            None,
            &evidence_ref,
            json!({"identityGranularity":"presence_only","reason":"trace_snapshot_does_not_capture_memory_ids"}),
        )
        .await?;
    }
    Ok(())
}

async fn attach_run_ledgers(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    output_id: Uuid,
    run_id: Uuid,
) -> Result<(), sqlx::Error> {
    let spend: Vec<(Uuid, String, f64, String, SqlxJson<Value>)> = sqlx::query_as(
        r#"SELECT id,kind,amount::float8,unit,meta
             FROM spend_events
            WHERE company_id=$1 AND run_id=$2 AND amount>=0
            ORDER BY created_at,id"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_all(&mut **tx)
    .await?;
    for (id, kind, amount, unit, meta) in spend {
        insert_resource(
            tx,
            company_id,
            output_id,
            "money",
            &kind,
            Some(amount),
            Some(&unit),
            &format!("spend_events:{id}"),
            json!({"binding":"exact_run_id","sourceMeta":meta.0}),
        )
        .await?;
    }

    let tools: Vec<(Uuid, SqlxJson<Value>)> = sqlx::query_as(
        r#"SELECT id,public_metadata
             FROM company_tool_cycle_checkpoints
            WHERE company_id=$1 AND run_id=$2 AND record_kind='tool_result'
            ORDER BY created_at,id"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_all(&mut **tx)
    .await?;
    for (id, metadata) in tools {
        let tool_name = text_field(&metadata.0, "tool_name").unwrap_or("unknown_tool");
        insert_resource(
            tx,
            company_id,
            output_id,
            "tool",
            tool_name,
            None,
            None,
            &format!("company_tool_cycle_checkpoints:{id}"),
            json!({"binding":"exact_run_id","publicMetadata":metadata.0}),
        )
        .await?;
    }

    let human: Vec<(Uuid, String, i64, String, String)> = sqlx::query_as(
        r#"SELECT id,reviewer_role,active_seconds,provenance,confidence
             FROM company_workflow_review_effort_receipts
            WHERE company_id=$1 AND run_id=$2
            ORDER BY recorded_at,id"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_all(&mut **tx)
    .await?;
    for (id, role, seconds, provenance, confidence) in human {
        insert_resource(
            tx,
            company_id,
            output_id,
            "human",
            &role,
            Some(seconds as f64),
            Some("seconds"),
            &format!("company_workflow_review_effort_receipts:{id}"),
            json!({"binding":"exact_run_id","provenance":provenance,"confidence":confidence}),
        )
        .await?;
    }

    let artifacts: Vec<(Uuid, String, i32)> = sqlx::query_as(
        r#"SELECT id,artifact_type,byte_size
             FROM company_blob_artifacts
            WHERE company_id=$1 AND run_id=$2
            ORDER BY created_at,id"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_all(&mut **tx)
    .await?;
    for (id, artifact_type, byte_size) in artifacts {
        insert_resource(
            tx,
            company_id,
            output_id,
            "artifact",
            &artifact_type,
            Some(f64::from(byte_size.max(0))),
            Some("bytes"),
            &format!("company_blob_artifacts:{id}"),
            json!({"binding":"exact_run_id","artifactId":id}),
        )
        .await?;
    }

    let quota: Vec<(Uuid, String, SqlxJson<Value>, DateTime<Utc>)> = sqlx::query_as(
        r#"SELECT id,provider_key,COALESCE(quota,'{}'::jsonb),evidence_as_of
             FROM company_provider_observations
            WHERE company_id=$1 AND details->>'runId'=$2
            ORDER BY evidence_as_of,id"#,
    )
    .bind(company_id)
    .bind(run_id.to_string())
    .fetch_all(&mut **tx)
    .await?;
    for (id, provider, quota, evidence_as_of) in quota {
        insert_resource(
            tx,
            company_id,
            output_id,
            "quota",
            &provider,
            None,
            None,
            &format!("company_provider_observations:{id}"),
            json!({"binding":"exact_run_id","quota":quota.0,"evidenceAsOf":evidence_as_of}),
        )
        .await?;
    }
    Ok(())
}

async fn attach_exact_value_events(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    output_id: Uuid,
    task_id: Uuid,
    output_ref: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"INSERT INTO company_output_value_attributions(
             company_id,output_attribution_id,value_event_id,attribution_note
           )
           SELECT $1,$2,event.id,
                  'exact output reference match in authoritative workflow value evidence'
             FROM company_workflow_value_events event
            WHERE event.company_id=$1 AND event.task_id=$3
              AND (
                   event.evidence_ref=$4 OR event.source_id=$4
                   OR event.metadata->>'outputRef'=$4
                   OR event.metadata->>'output_ref'=$4
              )
           ON CONFLICT(company_id,output_attribution_id,value_event_id) DO NOTHING"#,
    )
    .bind(company_id)
    .bind(output_id)
    .bind(task_id)
    .bind(output_ref)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn reconcile_company(
    pool: &PgPool,
    company_id: Uuid,
    output_limit: i64,
) -> Result<u64, sqlx::Error> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtext('hsm.company-output-lineage.v1'),hashtext($1::text))",
    )
    .bind(company_id)
    .execute(&mut *tx)
    .await?;
    let candidates: Vec<OutputCandidate> = sqlx::query_as(
        r#"SELECT frame.id AS frame_id,frame.workflow_run_id,
                  run.id AS effective_run_id,run.task_id,
                  CASE jsonb_typeof(item.value)
                    WHEN 'string' THEN item.value#>>'{}'
                    WHEN 'object' THEN COALESCE(
                        item.value->>'ref',item.value->>'artifact',item.value->>'id'
                    )
                  END AS output_ref,
                  item.value AS raw_output_ref,
                  frame.output_digest,frame.finished_at AS evidence_as_of,
                  run.started_at AS run_started_at,run.finished_at AS run_finished_at,
                  run.company_agent_id,run.meta AS run_meta
             FROM company_workflow_frames frame
             CROSS JOIN LATERAL jsonb_array_elements(frame.output_refs) item(value)
             JOIN agent_runs_stored run
               ON run.company_id=frame.company_id
              AND run.id=COALESCE(frame.node_run_id,frame.workflow_run_id)
            WHERE frame.company_id=$1 AND frame.status='succeeded'
              AND frame.finished_at IS NOT NULL
              AND run.status='success' AND run.finished_at IS NOT NULL
              AND run.task_id IS NOT NULL
              AND CASE jsonb_typeof(item.value)
                    WHEN 'string' THEN char_length(btrim(item.value#>>'{}')) BETWEEN 1 AND 2048
                    WHEN 'object' THEN char_length(btrim(COALESCE(
                        item.value->>'ref',item.value->>'artifact',item.value->>'id',''
                    ))) BETWEEN 1 AND 2048
                    ELSE false
                  END
              AND NOT EXISTS(
                  SELECT 1 FROM company_output_attributions output
                   WHERE output.company_id=frame.company_id
                     AND output.output_kind='workflow_frame_output'
                     AND output.output_ref=CASE jsonb_typeof(item.value)
                       WHEN 'string' THEN item.value#>>'{}'
                       WHEN 'object' THEN COALESCE(
                           item.value->>'ref',item.value->>'artifact',item.value->>'id'
                       ) END
              )
            ORDER BY frame.finished_at,frame.id,output_ref
            LIMIT $2"#,
    )
    .bind(company_id)
    .bind(output_limit)
    .fetch_all(&mut *tx)
    .await?;

    let mut appended = 0_u64;
    for candidate in candidates {
        let digest = format!("{:x}", Sha256::digest(candidate.output_ref.as_bytes()));
        let request_payload = json!({
            "schema":"company_output_lineage_derivation.v1",
            "producer":PRODUCER,
            "frameId":candidate.frame_id,
            "workflowRunId":candidate.workflow_run_id,
            "effectiveRunId":candidate.effective_run_id,
            "outputRef":candidate.output_ref,
            "rawOutputRef":candidate.raw_output_ref.0
        });
        let output_id: Option<Uuid> = sqlx::query_scalar(
            r#"INSERT INTO company_output_attributions(
                 company_id,output_kind,output_ref,task_id,run_id,evidence_as_of,
                 evidence,actor,idempotency_key,request_payload
               ) VALUES($1,'workflow_frame_output',$2,$3,$4,$5,$6,$7,$8,$9)
               ON CONFLICT(company_id,output_kind,output_ref) DO NOTHING
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(&candidate.output_ref)
        .bind(candidate.task_id)
        .bind(candidate.effective_run_id)
        .bind(candidate.evidence_as_of)
        .bind(SqlxJson(json!({
            "schema":"company_output_lineage_evidence.v1",
            "source":"company_workflow_frames",
            "frameId":candidate.frame_id,
            "workflowRunId":candidate.workflow_run_id,
            "effectiveRunId":candidate.effective_run_id,
            "outputDigest":candidate.output_digest,
            "rawOutputRef":candidate.raw_output_ref.0,
            "sourceLedgersRemainAuthoritative":true
        })))
        .bind(PRODUCER)
        .bind(format!("{PRODUCER}:{}:{digest}", candidate.frame_id))
        .bind(SqlxJson(request_payload))
        .fetch_optional(&mut *tx)
        .await?;
        let Some(output_id) = output_id else {
            continue;
        };
        attach_run_identity(&mut tx, company_id, output_id, &candidate).await?;
        attach_trace_context(&mut tx, company_id, output_id, candidate.effective_run_id).await?;
        attach_run_ledgers(&mut tx, company_id, output_id, candidate.effective_run_id).await?;
        attach_exact_value_events(
            &mut tx,
            company_id,
            output_id,
            candidate.task_id,
            &candidate.output_ref,
        )
        .await?;
        appended += 1;
    }
    tx.commit().await?;
    Ok(appended)
}

pub(crate) async fn reconcile_output_lineage(
    pool: &PgPool,
    company_limit: i64,
    output_limit_per_company: i64,
) -> Result<u64, sqlx::Error> {
    if !(1..=1_000).contains(&company_limit) || !(1..=1_000).contains(&output_limit_per_company) {
        return Err(sqlx::Error::Protocol(
            "resilience output-lineage limits must be between 1 and 1000".into(),
        ));
    }
    let company_ids: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM companies ORDER BY id LIMIT $1")
            .bind(company_limit)
            .fetch_all(pool)
            .await?;
    let mut appended = 0;
    for company_id in company_ids {
        // A single company's error must not abort lineage reconciliation for
        // every company ordered after it on this tick; log with the company
        // id and keep reconciling the rest of the batch.
        match reconcile_company(pool, company_id, output_limit_per_company).await {
            Ok(count) => appended += count,
            Err(error) => tracing::warn!(
                target: "hsm.company_resilience",
                %company_id,
                %error,
                "output lineage reconciliation failed for company"
            ),
        }
    }
    Ok(appended)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn terminal_frame_output_gets_exact_run_resource_and_value_lineage(pool: PgPool) {
        let company_id = Uuid::new_v4();
        let task_id = Uuid::new_v4();
        let run_id = Uuid::new_v4();
        let output_ref = format!("artifact:{}", Uuid::new_v4());
        sqlx::query("INSERT INTO companies(id,slug,display_name) VALUES($1,$2,'Lineage producer')")
            .bind(company_id)
            .bind(format!("lineage-producer-{company_id}"))
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO tasks(id,company_id,title,display_number) VALUES($1,$2,'Output work',1)",
        )
        .bind(task_id)
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO agent_runs_stored(
                 id,company_id,task_id,external_system,status,started_at,finished_at,meta
               ) VALUES($1,$2,$3,'hsm','success',now()-interval '10 seconds',now(),$4)"#,
        )
        .bind(run_id)
        .bind(company_id)
        .bind(task_id)
        .bind(SqlxJson(json!({"provider":"openrouter","model":"model-a"})))
        .execute(&pool)
        .await
        .unwrap();
        let definition_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_workflow_definitions(company_id,slug,created_by) VALUES($1,'lineage','test') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let version_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_workflow_definition_versions(
                 company_id,definition_id,version,source_text,source_hash,
                 definition_hash,compiled_ir,created_by
               ) VALUES($1,$2,1,'source',$3,$4,$5,'test') RETURNING id"#,
        )
        .bind(company_id)
        .bind(definition_id)
        .bind(format!("sha256:{}", "a".repeat(64)))
        .bind(format!("sha256:{}", "b".repeat(64)))
        .bind(SqlxJson(json!({
            "schema":"hsm.company_os.workflow_definition.v2",
            "name":"Lineage","version":1,
            "root":{"kind":"sequence","id":"root","children":[]}
        })))
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_workflow_frames(
                 company_id,workflow_run_id,workflow_task_id,workflow_definition_id,
                 workflow_definition_version_id,definition_version,definition_hash,
                 node_id,node_kind,node_order,attempt,status,start_event_seq,end_event_seq,
                 output_digest,output_refs,node_task_id,node_run_id,finished_at
               ) VALUES($1,$2,$3,$4,$5,1,$6,'produce','task',0,1,'succeeded',1,1,$7,$8,$3,$2,now())"#,
        )
        .bind(company_id)
        .bind(run_id)
        .bind(task_id)
        .bind(definition_id)
        .bind(version_id)
        .bind(format!("sha256:{}", "b".repeat(64)))
        .bind(format!("sha256:{}", "c".repeat(64)))
        .bind(SqlxJson(json!([output_ref])))
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO spend_events(company_id,task_id,run_id,kind,amount,unit) VALUES($1,$2,$3,'llm',0.25,'usd')",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(run_id)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO company_tool_cycle_journal_heads(company_id,run_id,cycle_session_id,cycle_turn) VALUES($1,$2,'lineage',1)",
        )
        .bind(company_id)
        .bind(run_id)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_tool_cycle_checkpoints(
                 company_id,run_id,task_id,cycle_session_id,cycle_turn,sequence,
                 record_kind,record_digest,public_metadata,encrypted_record
               ) VALUES($1,$2,$3,'lineage',1,0,'tool_result',$4,
                        '{"tool_name":"search","status":"ok"}','enc:v2:test')"#,
        )
        .bind(company_id)
        .bind(run_id)
        .bind(task_id)
        .bind("d".repeat(64))
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO agent_run_traces(
                 company_id,run_id,task_id,actor,prompt_hash,context_snapshot,outcome,
                 skill_snapshot_slug,trace_complete
               ) VALUES($1,$2,$3,'worker',$4,$5,'success','operator-chat',true)"#,
        )
        .bind(company_id)
        .bind(run_id)
        .bind(task_id)
        .bind("e".repeat(64))
        .bind(SqlxJson(
            json!({"has_memories":true,"skill_slugs":["research"]}),
        ))
        .execute(&pool)
        .await
        .unwrap();
        // A newer, incomplete header for the same run must never become
        // output lineage evidence while terminal reconciliation is running.
        sqlx::query(
            r#"INSERT INTO agent_run_traces(
                 company_id,run_id,task_id,actor,prompt_hash,context_snapshot,outcome,
                 skill_snapshot_slug,trace_complete
               ) VALUES($1,$2,$3,'worker',$4,$5,'settlement_pending','pending-skill',false)"#,
        )
        .bind(company_id)
        .bind(run_id)
        .bind(task_id)
        .bind("pending".repeat(64))
        .bind(SqlxJson(json!({"skill_slugs":["pending-skill"]})))
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_blob_artifacts(
                 company_id,artifact_type,fil_one_bucket,fil_one_key,byte_size,task_id,run_id
               ) VALUES($1,'delivery','lineage',$2,42,$3,$4)"#,
        )
        .bind(company_id)
        .bind(Uuid::new_v4().to_string())
        .bind(task_id)
        .bind(run_id)
        .execute(&pool)
        .await
        .unwrap();
        let workflow_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_workflow_states(company_id,workflow_key,title) VALUES($1,'lineage','Lineage') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let customer_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_customers(company_id,name) VALUES($1,'Customer') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_workflow_review_effort_receipts(
                 company_id,workflow_id,workflow_version,task_id,run_id,
                 reviewer_subject_hash,reviewer_role,measurement_method,active_seconds,
                 provenance,confidence,source_type,source_id,idempotency_key,retention_until
               ) VALUES($1,$2,'v1',$3,$4,$5,'operator','operator_entered',30,
                        'operator_supplied','high','test','human-1','human-1',now()+interval '1 year')"#,
        )
        .bind(company_id)
        .bind(workflow_id)
        .bind(task_id)
        .bind(run_id)
        .bind("f".repeat(64))
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_workflow_value_events(
                 company_id,workflow_id,workflow_version,task_id,customer_id,value_type,
                 evidence_status,amount,unit,currency,provenance,confidence,source_type,
                 source_id,evidence_ref,idempotency_key,occurred_at
               ) VALUES($1,$2,'v1',$3,$4,'quality','estimated',1,'count',NULL,
                        'operator_supplied','medium','test',$5,$5,'value-1',now())"#,
        )
        .bind(company_id)
        .bind(workflow_id)
        .bind(task_id)
        .bind(customer_id)
        .bind(&output_ref)
        .execute(&pool)
        .await
        .unwrap();

        assert_eq!(reconcile_output_lineage(&pool, 10, 10).await.unwrap(), 1);
        assert_eq!(reconcile_output_lineage(&pool, 10, 10).await.unwrap(), 0);
        let kinds: Vec<String> = sqlx::query_scalar(
            r#"SELECT resource.resource_kind
                 FROM company_output_resource_attributions resource
                 JOIN company_output_attributions output
                   ON output.company_id=resource.company_id
                  AND output.id=resource.output_attribution_id
                WHERE output.company_id=$1 AND output.output_ref=$2
                ORDER BY resource.resource_kind"#,
        )
        .bind(company_id)
        .bind(&output_ref)
        .fetch_all(&pool)
        .await
        .unwrap();
        for required in [
            "artifact", "human", "memory", "model", "money", "provider", "skill", "time", "tool",
        ] {
            assert!(
                kinds.iter().any(|kind| kind == required),
                "missing {required}: {kinds:?}"
            );
        }
        let pending_skill_links: i64 = sqlx::query_scalar(
            r#"SELECT count(*)
                 FROM company_output_resource_attributions resource
                 JOIN company_output_attributions output
                   ON output.company_id=resource.company_id
                  AND output.id=resource.output_attribution_id
                WHERE output.company_id=$1
                  AND output.output_ref=$2
                  AND resource.resource_ref='pending-skill'"#,
        )
        .bind(company_id)
        .bind(&output_ref)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(pending_skill_links, 0);
        let value_links: i64 = sqlx::query_scalar(
            r#"SELECT count(*) FROM company_output_value_attributions value_link
                JOIN company_output_attributions output
                  ON output.company_id=value_link.company_id
                 AND output.id=value_link.output_attribution_id
               WHERE output.company_id=$1 AND output.output_ref=$2"#,
        )
        .bind(company_id)
        .bind(output_ref)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(value_links, 1);
    }
}
