use serde_json::Value;

use super::*;

impl PostgresDecisionEpisodeRepository {
    pub async fn bind_execution_tx(
        tx: &mut Transaction<'_, Postgres>,
        company_id: Uuid,
        episode_id: Uuid,
        source_kind: DecisionExecutionSourceKind,
        source_execution_id: Uuid,
        bound_by: &str,
    ) -> Result<DecisionExecutionBindingRecord, DecisionEpisodeStoreError> {
        validate_binding_actor(bound_by)?;
        let episode = load_in_transaction(tx, company_id, episode_id, true).await?;
        if episode.snapshot.resolution.is_none() {
            return Err(DecisionEpisodeStoreError::Domain(DecisionEpisodeError {
                code: "resolution_required",
                field: "execution_binding",
            }));
        }

        let (source_event_id, source_version, source_status, source_document) = match source_kind {
            DecisionExecutionSourceKind::CommandExecution => {
                let row = sqlx::query_as::<_, (String, Json<Value>)>(
                    "SELECT status, receipt FROM company_command_execution_receipts \
                     WHERE company_id=$1 AND execution_id=$2",
                )
                .bind(company_id)
                .bind(source_execution_id)
                .fetch_optional(&mut **tx)
                .await?
                .ok_or(DecisionEpisodeStoreError::ExecutionSourceNotFound)?;
                (None, None, row.0, row.1 .0)
            }
            DecisionExecutionSourceKind::ToolExecution => {
                let source = replay_tool_execution(tx, company_id, source_execution_id).await?;
                (
                    Some(source.event_id),
                    Some(source.version),
                    source.status,
                    source.snapshot,
                )
            }
        };
        let binding_id = Uuid::new_v4();
        let inserted = sqlx::query_as::<_, ExecutionBindingRow>(
            r#"INSERT INTO company_decision_execution_bindings
                   (company_id,episode_id,id,source_kind,source_execution_id,
                    source_event_id,source_version,source_status,source_document,bound_by)
               VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)
               ON CONFLICT (company_id,episode_id,source_kind,source_execution_id)
               DO NOTHING
               RETURNING id,company_id,episode_id,source_kind,source_execution_id,
                         source_event_id,source_version,source_status,source_digest,
                         bound_by,bound_at"#,
        )
        .bind(company_id)
        .bind(episode_id)
        .bind(binding_id)
        .bind(source_kind.as_str())
        .bind(source_execution_id)
        .bind(source_event_id)
        .bind(source_version)
        .bind(&source_status)
        .bind(Json(source_document))
        .bind(bound_by)
        .fetch_optional(&mut **tx)
        .await?;
        match inserted {
            Some(row) => execution_binding_from_row(row),
            None => {
                let row = sqlx::query_as::<_, ExecutionBindingRow>(
                    "SELECT id,company_id,episode_id,source_kind,source_execution_id,\
                            source_event_id,source_version,source_status,source_digest,\
                            bound_by,bound_at \
                     FROM company_decision_execution_bindings \
                     WHERE company_id=$1 AND episode_id=$2 AND source_kind=$3 \
                       AND source_execution_id=$4",
                )
                .bind(company_id)
                .bind(episode_id)
                .bind(source_kind.as_str())
                .bind(source_execution_id)
                .fetch_one(&mut **tx)
                .await?;
                execution_binding_from_row(row)
            }
        }
    }

    pub async fn bind_settlement_tx(
        tx: &mut Transaction<'_, Postgres>,
        company_id: Uuid,
        episode_id: Uuid,
        execution_binding_id: Uuid,
        bound_by: &str,
    ) -> Result<DecisionSettlementBindingRecord, DecisionEpisodeStoreError> {
        validate_binding_actor(bound_by)?;
        set_tenant(tx, company_id).await?;
        let source = sqlx::query_as::<_, (String, Uuid)>(
            "SELECT source_kind,source_execution_id \
             FROM company_decision_execution_bindings \
             WHERE company_id=$1 AND episode_id=$2 AND id=$3 FOR SHARE",
        )
        .bind(company_id)
        .bind(episode_id)
        .bind(execution_binding_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(DecisionEpisodeStoreError::NotFound)?;
        if source.0 != DecisionExecutionSourceKind::ToolExecution.as_str() {
            return Err(DecisionEpisodeStoreError::SettlementEvidenceUnavailable);
        }
        let tool = replay_tool_execution(tx, company_id, source.1).await?;
        let disposition = match tool
            .snapshot
            .pointer("/flow/governed_effect/state")
            .and_then(Value::as_str)
        {
            Some("committed") => DecisionSettlementDisposition::Committed,
            Some("failed") => DecisionSettlementDisposition::Failed,
            Some("reconcile_required") => DecisionSettlementDisposition::Unknown,
            _ => return Err(DecisionEpisodeStoreError::SettlementEvidenceUnavailable),
        };
        let binding_id = Uuid::new_v4();
        let inserted = sqlx::query_as::<_, SettlementBindingRow>(
            r#"INSERT INTO company_decision_settlement_bindings
                   (company_id,episode_id,id,execution_binding_id,evidence_kind,
                    source_event_id,source_version,disposition,evidence_document,bound_by)
               VALUES($1,$2,$3,$4,'governed_tool_execution_event',$5,$6,$7,$8,$9)
               ON CONFLICT (company_id,episode_id,execution_binding_id,source_version)
               DO NOTHING
               RETURNING id,company_id,episode_id,execution_binding_id,evidence_kind,
                         source_event_id,source_version,disposition,evidence_digest,
                         bound_by,bound_at"#,
        )
        .bind(company_id)
        .bind(episode_id)
        .bind(binding_id)
        .bind(execution_binding_id)
        .bind(tool.event_id)
        .bind(tool.version)
        .bind(disposition.as_str())
        .bind(Json(tool.snapshot))
        .bind(bound_by)
        .fetch_optional(&mut **tx)
        .await?;
        match inserted {
            Some(row) => settlement_binding_from_row(row),
            None => {
                let row = sqlx::query_as::<_, SettlementBindingRow>(
                    "SELECT id,company_id,episode_id,execution_binding_id,evidence_kind,\
                            source_event_id,source_version,disposition,evidence_digest,\
                            bound_by,bound_at \
                     FROM company_decision_settlement_bindings \
                     WHERE company_id=$1 AND episode_id=$2 AND execution_binding_id=$3 \
                       AND source_version=$4",
                )
                .bind(company_id)
                .bind(episode_id)
                .bind(execution_binding_id)
                .bind(tool.version)
                .fetch_one(&mut **tx)
                .await?;
                settlement_binding_from_row(row)
            }
        }
    }

    pub async fn load_action_bindings_tx(
        tx: &mut Transaction<'_, Postgres>,
        company_id: Uuid,
        episode_id: Uuid,
    ) -> Result<
        (
            Vec<DecisionExecutionBindingRecord>,
            Vec<DecisionSettlementBindingRecord>,
        ),
        DecisionEpisodeStoreError,
    > {
        set_tenant(tx, company_id).await?;
        let execution_rows = sqlx::query_as::<_, ExecutionBindingRow>(
            "SELECT id,company_id,episode_id,source_kind,source_execution_id,\
                    source_event_id,source_version,source_status,source_digest,bound_by,bound_at \
             FROM company_decision_execution_bindings \
             WHERE company_id=$1 AND episode_id=$2 ORDER BY bound_at,id",
        )
        .bind(company_id)
        .bind(episode_id)
        .fetch_all(&mut **tx)
        .await?;
        let settlement_rows = sqlx::query_as::<_, SettlementBindingRow>(
            "SELECT id,company_id,episode_id,execution_binding_id,evidence_kind,\
                    source_event_id,source_version,disposition,evidence_digest,bound_by,bound_at \
             FROM company_decision_settlement_bindings \
             WHERE company_id=$1 AND episode_id=$2 ORDER BY bound_at,id",
        )
        .bind(company_id)
        .bind(episode_id)
        .fetch_all(&mut **tx)
        .await?;
        Ok((
            execution_rows
                .into_iter()
                .map(execution_binding_from_row)
                .collect::<Result<_, _>>()?,
            settlement_rows
                .into_iter()
                .map(settlement_binding_from_row)
                .collect::<Result<_, _>>()?,
        ))
    }
}

type ExecutionBindingRow = (
    Uuid,
    Uuid,
    Uuid,
    String,
    Uuid,
    Option<Uuid>,
    Option<i64>,
    String,
    String,
    String,
    DateTime<Utc>,
);

type SettlementBindingRow = (
    Uuid,
    Uuid,
    Uuid,
    Uuid,
    String,
    Uuid,
    i64,
    String,
    String,
    String,
    DateTime<Utc>,
);

fn execution_binding_from_row(
    row: ExecutionBindingRow,
) -> Result<DecisionExecutionBindingRecord, DecisionEpisodeStoreError> {
    let source_kind = match row.3.as_str() {
        "command_execution" => DecisionExecutionSourceKind::CommandExecution,
        "tool_execution" => DecisionExecutionSourceKind::ToolExecution,
        _ => {
            return Err(DecisionEpisodeStoreError::Integrity {
                code: "unknown_execution_binding_source_kind",
                sequence: row.6.unwrap_or(0),
            })
        }
    };
    Ok(DecisionExecutionBindingRecord {
        binding_id: row.0,
        company_id: row.1,
        episode_id: row.2,
        source_kind,
        source_execution_id: row.4,
        source_event_id: row.5,
        source_version: row.6,
        source_status: row.7,
        source_digest: row.8,
        bound_by: row.9,
        bound_at: row.10,
    })
}

fn settlement_binding_from_row(
    row: SettlementBindingRow,
) -> Result<DecisionSettlementBindingRecord, DecisionEpisodeStoreError> {
    let disposition = match row.7.as_str() {
        "committed" => DecisionSettlementDisposition::Committed,
        "failed" => DecisionSettlementDisposition::Failed,
        "unknown" => DecisionSettlementDisposition::Unknown,
        _ => {
            return Err(DecisionEpisodeStoreError::Integrity {
                code: "unknown_settlement_disposition",
                sequence: row.6,
            })
        }
    };
    Ok(DecisionSettlementBindingRecord {
        binding_id: row.0,
        company_id: row.1,
        episode_id: row.2,
        execution_binding_id: row.3,
        evidence_kind: row.4,
        source_event_id: row.5,
        source_version: row.6,
        disposition,
        evidence_digest: row.8,
        bound_by: row.9,
        bound_at: row.10,
    })
}

struct ReplayedToolExecution {
    event_id: Uuid,
    version: i64,
    status: String,
    snapshot: Value,
}

type ToolExecutionEventRow = (Uuid, i64, String, Option<Json<Value>>, Option<Json<Value>>);

async fn replay_tool_execution(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    execution_id: Uuid,
) -> Result<ReplayedToolExecution, DecisionEpisodeStoreError> {
    let rows = sqlx::query_as::<_, ToolExecutionEventRow>(
        "SELECT id,aggregate_version,event_type,from_snapshot,snapshot \
         FROM company_tool_execution_events \
         WHERE company_id=$1 AND execution_id=$2 ORDER BY aggregate_version",
    )
    .bind(company_id)
    .bind(execution_id)
    .fetch_all(&mut **tx)
    .await?;
    if rows.is_empty() {
        return Err(DecisionEpisodeStoreError::ExecutionSourceNotFound);
    }
    let mut accumulated: Option<Value> = None;
    let mut latest_event_id = Uuid::nil();
    let mut latest_version = 0;
    let execution_identity = execution_id.to_string();
    let company_identity = company_id.to_string();
    for (index, (event_id, version, event_type, from_snapshot, snapshot)) in
        rows.into_iter().enumerate()
    {
        let expected_version = index as i64 + 1;
        if version != expected_version {
            return Err(DecisionEpisodeStoreError::Integrity {
                code: "tool_execution_version_gap",
                sequence: version,
            });
        }
        let from_snapshot = from_snapshot.map(|value| value.0);
        let snapshot = snapshot.map(|value| value.0);
        if version == 1 {
            if event_type != "tool_execution_baseline.v1"
                || from_snapshot.is_some()
                || snapshot.is_none()
            {
                return Err(DecisionEpisodeStoreError::Integrity {
                    code: "invalid_tool_execution_baseline",
                    sequence: version,
                });
            }
        } else if from_snapshot != accumulated {
            return Err(DecisionEpisodeStoreError::Integrity {
                code: "tool_execution_predecessor_mismatch",
                sequence: version,
            });
        } else if !matches!(
            (event_type.as_str(), snapshot.as_ref()),
            ("tool_execution_changed.v1", Some(_)) | ("tool_execution_deleted.v1", None)
        ) {
            return Err(DecisionEpisodeStoreError::Integrity {
                code: "invalid_tool_execution_transition",
                sequence: version,
            });
        }
        if let Some(document) = snapshot.as_ref() {
            if document.get("id").and_then(Value::as_str) != Some(execution_identity.as_str())
                || document.get("company_id").and_then(Value::as_str)
                    != Some(company_identity.as_str())
            {
                return Err(DecisionEpisodeStoreError::Integrity {
                    code: "tool_execution_identity_mismatch",
                    sequence: version,
                });
            }
        }
        accumulated = snapshot;
        latest_event_id = event_id;
        latest_version = version;
    }
    let snapshot = accumulated.ok_or(DecisionEpisodeStoreError::ExecutionSourceNotFound)?;
    let status = snapshot
        .get("status")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or(DecisionEpisodeStoreError::Integrity {
            code: "tool_execution_status_missing",
            sequence: latest_version,
        })?
        .to_owned();
    Ok(ReplayedToolExecution {
        event_id: latest_event_id,
        version: latest_version,
        status,
        snapshot,
    })
}

fn validate_binding_actor(bound_by: &str) -> Result<(), DecisionEpisodeStoreError> {
    if bound_by.trim().is_empty() || bound_by.len() > 256 {
        return Err(DecisionEpisodeStoreError::InvalidBindingActor);
    }
    Ok(())
}
