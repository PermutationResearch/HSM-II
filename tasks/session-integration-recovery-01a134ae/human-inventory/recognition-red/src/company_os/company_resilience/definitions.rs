use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeSet;
use uuid::Uuid;

const ATTRACTOR_SCHEMA_V1: &str = "company_attractor_definition.v1";
const ATTRACTOR_SCHEMA_V2: &str = "company_attractor_definition.v2";
const MINIMUM_OPERATING_SET_SCHEMA: &str = "company_minimum_viable_operating_set.v1";
const MAX_NAME_CHARS: usize = 200;
const MAX_IDENTIFIER_CHARS: usize = 200;
const MAX_CONDITIONS: usize = 100;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AttractorDefinitionV1 {
    #[serde(rename = "schema")]
    _schema: String,
    definition_id: Uuid,
    name: String,
    regime_id: String,
    desired_conditions: Vec<NamedCondition>,
    stability_criteria: Vec<NamedCondition>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ComparisonOperator {
    Gte,
    Lte,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct MeasurableCondition {
    pub(super) id: String,
    pub(super) description: String,
    pub(super) evidence_source: String,
    pub(super) metric: String,
    pub(super) operator: ComparisonOperator,
    pub(super) target: f64,
    #[serde(default)]
    pub(super) tolerance: f64,
    pub(super) weight: f64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct AttractorMeasurementPolicy {
    pub(super) sample_interval_seconds: i64,
    pub(super) convergence_window_seconds: i64,
    pub(super) stability_window_seconds: i64,
    pub(super) minimum_stable_observations: i64,
    pub(super) basin_radius: f64,
    pub(super) convergence_epsilon_per_hour: f64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct MeasurableAttractorDefinition {
    pub(super) schema: String,
    pub(super) definition_id: Uuid,
    pub(super) name: String,
    pub(super) regime_id: String,
    pub(super) desired_conditions: Vec<MeasurableCondition>,
    pub(super) stability_criteria: Vec<MeasurableCondition>,
    pub(super) measurement_policy: AttractorMeasurementPolicy,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NamedCondition {
    id: String,
    description: String,
    evidence_source: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MinimumOperatingSetDefinition {
    schema: String,
    definition_id: Uuid,
    name: String,
    capabilities: Vec<MinimumCapability>,
    recovery_objectives: Vec<RecoveryObjective>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MinimumCapability {
    id: String,
    required_status: RequiredCapabilityStatus,
    evidence_source: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RequiredCapabilityStatus {
    Available,
    AvailableOrStressed,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RecoveryObjective {
    capability_id: String,
    objective: String,
    evidence_source: String,
}

fn require_text(value: &str, field: &str, max_chars: usize) -> Result<(), String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(format!("{field} cannot be empty"));
    }
    if trimmed.chars().count() > max_chars {
        return Err(format!("{field} exceeds {max_chars} characters"));
    }
    Ok(())
}

fn require_unique_ids<'a>(
    ids: impl IntoIterator<Item = &'a str>,
    field: &str,
) -> Result<(), String> {
    let mut unique = BTreeSet::new();
    for id in ids {
        require_text(id, field, MAX_IDENTIFIER_CHARS)?;
        if !unique.insert(id.trim()) {
            return Err(format!("{field} contains duplicate id {id}"));
        }
    }
    Ok(())
}

fn validate_attractor_identity(
    definition_id: Uuid,
    name: &str,
    regime_id: &str,
) -> Result<(), String> {
    if definition_id.is_nil() {
        return Err("attractor_definition.definitionId cannot be nil".to_string());
    }
    require_text(name, "attractor_definition.name", MAX_NAME_CHARS)?;
    require_text(
        regime_id,
        "attractor_definition.regimeId",
        MAX_IDENTIFIER_CHARS,
    )
}

fn validate_named_conditions(
    desired_conditions: &[NamedCondition],
    stability_criteria: &[NamedCondition],
) -> Result<(), String> {
    if desired_conditions.is_empty() || desired_conditions.len() > MAX_CONDITIONS {
        return Err(format!(
            "attractor_definition.desiredConditions must contain 1..={MAX_CONDITIONS} items"
        ));
    }
    if stability_criteria.is_empty() || stability_criteria.len() > MAX_CONDITIONS {
        return Err(format!(
            "attractor_definition.stabilityCriteria must contain 1..={MAX_CONDITIONS} items"
        ));
    }
    require_unique_ids(
        desired_conditions
            .iter()
            .map(|condition| condition.id.as_str()),
        "attractor_definition.desiredConditions",
    )?;
    require_unique_ids(
        stability_criteria
            .iter()
            .map(|condition| condition.id.as_str()),
        "attractor_definition.stabilityCriteria",
    )?;
    for condition in desired_conditions.iter().chain(stability_criteria.iter()) {
        require_text(
            &condition.description,
            "attractor_definition condition description",
            1_000,
        )?;
        require_text(
            &condition.evidence_source,
            "attractor_definition condition evidenceSource",
            MAX_IDENTIFIER_CHARS,
        )?;
    }
    Ok(())
}

const MEASURABLE_ATTRACTOR_METRICS: &[&str] = &[
    "capacity.budget_utilization",
    "capacity.execution_utilization",
    "feedback.blocking_7d_count",
    "feedback.pending_policy_proposals",
    "memory.bytes",
    "memory.bytes_added_7d",
    "memory.entries",
    "memory.entries_added_7d",
    "projection.drifted_aggregate_count",
    "provider.health_score",
    "quality.minimum_threshold_distance",
    "review.backlog_count",
    "review.oldest_age_hours",
    "run.failed_24h_count",
    "run.terminal_7d_count",
    "skill.active_agent_count",
    "skill.declared_agent_count",
    "task.blocked_count",
    "task.dependency_blocked_count",
    "task.oldest_open_age_hours",
    "task.open_count",
];

pub(super) fn is_measurable_metric(metric: &str) -> bool {
    MEASURABLE_ATTRACTOR_METRICS.contains(&metric)
}

fn validate_measurable_conditions(
    desired_conditions: &[MeasurableCondition],
    stability_criteria: &[MeasurableCondition],
) -> Result<(), String> {
    if desired_conditions.is_empty() || desired_conditions.len() > MAX_CONDITIONS {
        return Err(format!(
            "attractor_definition.desiredConditions must contain 1..={MAX_CONDITIONS} items"
        ));
    }
    if stability_criteria.is_empty() || stability_criteria.len() > MAX_CONDITIONS {
        return Err(format!(
            "attractor_definition.stabilityCriteria must contain 1..={MAX_CONDITIONS} items"
        ));
    }
    require_unique_ids(
        desired_conditions
            .iter()
            .map(|condition| condition.id.as_str()),
        "attractor_definition.desiredConditions",
    )?;
    require_unique_ids(
        stability_criteria
            .iter()
            .map(|condition| condition.id.as_str()),
        "attractor_definition.stabilityCriteria",
    )?;
    for condition in desired_conditions.iter().chain(stability_criteria.iter()) {
        require_text(
            &condition.description,
            "attractor_definition condition description",
            1_000,
        )?;
        require_text(
            &condition.evidence_source,
            "attractor_definition condition evidenceSource",
            MAX_IDENTIFIER_CHARS,
        )?;
        if !is_measurable_metric(&condition.metric) {
            return Err(format!(
                "attractor_definition condition metric {} is not in the measurable metric catalog",
                condition.metric
            ));
        }
        if !condition.target.is_finite()
            || !condition.tolerance.is_finite()
            || condition.tolerance < 0.0
            || !condition.weight.is_finite()
            || condition.weight <= 0.0
            || condition.weight > 1_000.0
        {
            return Err(format!(
                "attractor_definition condition {} has invalid target, tolerance, or weight",
                condition.id
            ));
        }
    }
    Ok(())
}

fn validate_measurement_policy(policy: &AttractorMeasurementPolicy) -> Result<(), String> {
    const MAX_WINDOW_SECONDS: i64 = 90 * 24 * 60 * 60;
    const MAX_WINDOW_SAMPLES: i64 = 10_000;
    if !(15..=86_400).contains(&policy.sample_interval_seconds)
        || !(policy.sample_interval_seconds..=MAX_WINDOW_SECONDS)
            .contains(&policy.convergence_window_seconds)
        || !(policy.sample_interval_seconds..=MAX_WINDOW_SECONDS)
            .contains(&policy.stability_window_seconds)
        || !(2..=10_000).contains(&policy.minimum_stable_observations)
        || !policy.basin_radius.is_finite()
        || policy.basin_radius < 0.0
        || policy.basin_radius > 1_000.0
        || !policy.convergence_epsilon_per_hour.is_finite()
        || policy.convergence_epsilon_per_hour < 0.0
        || policy.convergence_epsilon_per_hour > 1_000.0
    {
        return Err(
            "attractor_definition.measurementPolicy is outside supported bounds".to_string(),
        );
    }
    let maximum_samples = policy
        .stability_window_seconds
        .saturating_div(policy.sample_interval_seconds)
        .saturating_add(1);
    let convergence_samples = policy
        .convergence_window_seconds
        .saturating_div(policy.sample_interval_seconds)
        .saturating_add(1);
    if maximum_samples > MAX_WINDOW_SAMPLES || convergence_samples > MAX_WINDOW_SAMPLES {
        return Err(
            "attractor_definition.measurementPolicy windows exceed the 10000-sample analytical bound"
                .to_string(),
        );
    }
    if policy.minimum_stable_observations > maximum_samples {
        return Err(
            "attractor_definition.measurementPolicy minimumStableObservations exceeds the stability window sampling capacity"
                .to_string(),
        );
    }
    Ok(())
}

pub(super) fn parse_measurable_attractor_definition(
    value: &Value,
) -> Result<Option<MeasurableAttractorDefinition>, String> {
    if value.get("schema").and_then(Value::as_str) != Some(ATTRACTOR_SCHEMA_V2) {
        return Ok(None);
    }
    let definition: MeasurableAttractorDefinition = serde_json::from_value(value.clone())
        .map_err(|error| format!("invalid attractor_definition: {error}"))?;
    validate_attractor_identity(
        definition.definition_id,
        &definition.name,
        &definition.regime_id,
    )?;
    validate_measurable_conditions(
        &definition.desired_conditions,
        &definition.stability_criteria,
    )?;
    validate_measurement_policy(&definition.measurement_policy)?;
    Ok(Some(definition))
}

pub(crate) fn validate_attractor_definition(value: &Value) -> Result<(), String> {
    let schema = value
        .get("schema")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if schema == ATTRACTOR_SCHEMA_V2 {
        parse_measurable_attractor_definition(value)?;
        return Ok(());
    }
    if schema != ATTRACTOR_SCHEMA_V1 {
        return Err(format!(
            "attractor_definition.schema must be {ATTRACTOR_SCHEMA_V1} or {ATTRACTOR_SCHEMA_V2}"
        ));
    }
    let definition: AttractorDefinitionV1 = serde_json::from_value(value.clone())
        .map_err(|error| format!("invalid attractor_definition: {error}"))?;
    // `schema` is a plain String field on AttractorDefinitionV1 deserialized
    // from the same JSON `schema` value already checked to equal
    // ATTRACTOR_SCHEMA_V1 above (line 351 returns early otherwise), so it
    // cannot differ here; a redundant re-check on it was removed.
    validate_attractor_identity(
        definition.definition_id,
        &definition.name,
        &definition.regime_id,
    )?;
    validate_named_conditions(
        &definition.desired_conditions,
        &definition.stability_criteria,
    )?;
    Ok(())
}

pub(crate) fn validate_minimum_operating_set(value: &Value) -> Result<(), String> {
    let definition: MinimumOperatingSetDefinition = serde_json::from_value(value.clone())
        .map_err(|error| format!("invalid minimum_viable_operating_set: {error}"))?;
    if definition.schema != MINIMUM_OPERATING_SET_SCHEMA {
        return Err(format!(
            "minimum_viable_operating_set.schema must be {MINIMUM_OPERATING_SET_SCHEMA}"
        ));
    }
    if definition.definition_id.is_nil() {
        return Err("minimum_viable_operating_set.definitionId cannot be nil".to_string());
    }
    require_text(
        &definition.name,
        "minimum_viable_operating_set.name",
        MAX_NAME_CHARS,
    )?;
    if definition.capabilities.is_empty() || definition.capabilities.len() > MAX_CONDITIONS {
        return Err(format!(
            "minimum_viable_operating_set.capabilities must contain 1..={MAX_CONDITIONS} items"
        ));
    }
    if definition.recovery_objectives.is_empty()
        || definition.recovery_objectives.len() > MAX_CONDITIONS
    {
        return Err(format!(
            "minimum_viable_operating_set.recoveryObjectives must contain 1..={MAX_CONDITIONS} items"
        ));
    }
    require_unique_ids(
        definition
            .capabilities
            .iter()
            .map(|capability| capability.id.as_str()),
        "minimum_viable_operating_set.capabilities",
    )?;
    let capability_ids: BTreeSet<_> = definition
        .capabilities
        .iter()
        .map(|capability| capability.id.trim())
        .collect();
    for capability in &definition.capabilities {
        let _required_status = &capability.required_status;
        require_text(
            &capability.evidence_source,
            "minimum_viable_operating_set capability evidenceSource",
            MAX_IDENTIFIER_CHARS,
        )?;
    }
    for objective in &definition.recovery_objectives {
        if !capability_ids.contains(objective.capability_id.trim()) {
            return Err(format!(
                "recovery objective references unknown capability {}",
                objective.capability_id
            ));
        }
        require_text(
            &objective.objective,
            "minimum_viable_operating_set recovery objective",
            1_000,
        )?;
        require_text(
            &objective.evidence_source,
            "minimum_viable_operating_set recovery evidenceSource",
            MAX_IDENTIFIER_CHARS,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn definitions_require_typed_unique_evidence_bound_members() {
        let attractor = json!({
            "schema":"company_attractor_definition.v1",
            "definitionId":Uuid::new_v4(),
            "name":"Profitable trusted delivery",
            "regimeId":"trusted_growth",
            "desiredConditions":[{"id":"margin","description":"Positive margin","evidenceSource":"workflow_value"}],
            "stabilityCriteria":[{"id":"quality","description":"Quality ratchet holds","evidenceSource":"quality_ratchet"}]
        });
        validate_attractor_definition(&attractor).unwrap();

        let minimum = json!({
            "schema":"company_minimum_viable_operating_set.v1",
            "definitionId":Uuid::new_v4(),
            "name":"Governed core",
            "capabilities":[{"id":"truthful_state","requiredStatus":"available","evidenceSource":"projection_drift"}],
            "recoveryObjectives":[{"capabilityId":"truthful_state","objective":"zero drift","evidenceSource":"projection_drift"}]
        });
        validate_minimum_operating_set(&minimum).unwrap();
    }

    #[test]
    fn definitions_reject_duplicates_and_unknown_recovery_capabilities() {
        let duplicate = json!({
            "schema":"company_attractor_definition.v1",
            "definitionId":Uuid::new_v4(),
            "name":"Duplicate",
            "regimeId":"duplicate",
            "desiredConditions":[
                {"id":"same","description":"one","evidenceSource":"a"},
                {"id":"same","description":"two","evidenceSource":"b"}
            ],
            "stabilityCriteria":[{"id":"stable","description":"stable","evidenceSource":"c"}]
        });
        assert!(validate_attractor_definition(&duplicate)
            .unwrap_err()
            .contains("duplicate"));

        let unknown = json!({
            "schema":"company_minimum_viable_operating_set.v1",
            "definitionId":Uuid::new_v4(),
            "name":"Unknown reference",
            "capabilities":[{"id":"truthful_state","requiredStatus":"available","evidenceSource":"projection_drift"}],
            "recoveryObjectives":[{"capabilityId":"billing","objective":"restore billing","evidenceSource":"billing"}]
        });
        assert!(validate_minimum_operating_set(&unknown)
            .unwrap_err()
            .contains("unknown capability"));
    }

    #[test]
    fn measurable_attractor_requires_catalog_metrics_and_bounded_sampling() {
        let measurable = json!({
            "schema":"company_attractor_definition.v2",
            "definitionId":Uuid::new_v4(),
            "name":"Reliable delivery",
            "regimeId":"reliable-delivery",
            "desiredConditions":[{
                "id":"few-blockers","description":"No blocking work",
                "evidenceSource":"company_tasks","metric":"task.blocked_count",
                "operator":"lte","target":0.0,"tolerance":0.0,"weight":1.0
            }],
            "stabilityCriteria":[{
                "id":"truthful-state","description":"No projection drift",
                "evidenceSource":"projection_drift","metric":"projection.drifted_aggregate_count",
                "operator":"lte","target":0.0,"tolerance":0.0,"weight":1.0
            }],
            "measurementPolicy":{
                "sampleIntervalSeconds":60,"convergenceWindowSeconds":3600,
                "stabilityWindowSeconds":600,"minimumStableObservations":3,
                "basinRadius":0.05,"convergenceEpsilonPerHour":0.001
            }
        });
        validate_attractor_definition(&measurable).unwrap();

        let mut unknown_metric = measurable.clone();
        unknown_metric["desiredConditions"][0]["metric"] = json!("invented.metric");
        assert!(validate_attractor_definition(&unknown_metric)
            .unwrap_err()
            .contains("metric catalog"));

        let mut impossible_window = measurable;
        impossible_window["measurementPolicy"]["minimumStableObservations"] = json!(100);
        assert!(validate_attractor_definition(&impossible_window)
            .unwrap_err()
            .contains("sampling capacity"));
    }
}
