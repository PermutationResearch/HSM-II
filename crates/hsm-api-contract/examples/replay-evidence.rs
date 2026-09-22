//! Offline verification of exported, frozen evidence. This command grants no authority.
use hsm_api_contract::{
    canonical_json_bytes, replay_plan_events, replay_verification, ExecutablePlanV1,
    PlanReplayEvent, PlanStepEvidenceV1, ReplayEvidenceMaterial, ReplayVerificationLimits,
    ReplayVerificationV1,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::BTreeMap, io::Read, process::ExitCode};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Input {
    Predicate {
        verification: ReplayVerificationV1,
        evidence: Vec<Material>,
    },
    Plan {
        plan: ExecutablePlanV1,
        task_id: Uuid,
        run_id: Uuid,
        events: Vec<PlanReplayEvent>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Material {
    evidence: PlanStepEvidenceV1,
    /// The retained JSON result, serialized by canonical_json_bytes before hashing.
    artifact: Value,
}

fn run() -> Result<Value, String> {
    // Bound the input before parsing or allocating per-artifact material.
    const MAX_INPUT: u64 = 64 * 1024 * 1024;
    let mut input = Vec::new();
    std::io::stdin()
        .take(MAX_INPUT + 1)
        .read_to_end(&mut input)
        .map_err(|error| error.to_string())?;
    if input.len() as u64 > MAX_INPUT {
        return Err("replay input exceeds 64 MiB".into());
    }
    match serde_json::from_slice::<Input>(&input).map_err(|error| error.to_string())? {
        Input::Predicate {
            verification,
            evidence,
        } => {
            let mut owned = BTreeMap::new();
            for material in evidence {
                let bytes = canonical_json_bytes(&material.artifact);
                if owned
                    .insert(material.evidence.evidence_id, (material.evidence, bytes))
                    .is_some()
                {
                    return Err("duplicate evidence ID".into());
                }
            }
            let materials = owned
                .iter()
                .map(|(id, (evidence, bytes))| {
                    (
                        *id,
                        ReplayEvidenceMaterial {
                            evidence,
                            artifact_bytes: bytes,
                        },
                    )
                })
                .collect();
            let accepted = replay_verification(
                &verification,
                &materials,
                ReplayVerificationLimits::default(),
            )
            .map_err(|error| error.to_string())?;
            Ok(json!({"accepted":accepted,"verification_digest":verification.verification_digest}))
        }
        Input::Plan {
            plan,
            task_id,
            run_id,
            events,
        } => {
            let state = replay_plan_events(&plan, task_id, run_id, &events)?;
            Ok(match state {
                Some(state) => {
                    json!({"status":state.status,"completed_outputs":state.completed_outputs,
                    "bindings":state.bindings,"suspension":state.suspension})
                }
                None => json!({"status":"unadmitted"}),
            })
        }
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(output) => {
            println!("{output}");
            if output.get("accepted") == Some(&Value::Bool(false)) {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(error) => {
            eprintln!("{}", json!({"error":error}));
            ExitCode::FAILURE
        }
    }
}
