use super::*;
use std::path::Path;

struct ReleaseRootEnv(Option<std::ffi::OsString>);

impl ReleaseRootEnv {
    const KEY: &str = "HSM_COMPANY_MODEL_RELEASE_ROOT";

    fn set(path: &Path) -> Self {
        let old = std::env::var_os(Self::KEY);
        std::env::set_var(Self::KEY, path);
        Self(old)
    }
}

impl Drop for ReleaseRootEnv {
    fn drop(&mut self) {
        match self.0.take() {
            Some(value) => std::env::set_var(Self::KEY, value),
            None => std::env::remove_var(Self::KEY),
        }
    }
}

fn stage_synthetic_receipts(root: &Path, company: Uuid, manifest: &Value, variant: u8) -> String {
    let config = b"{}";
    let weights = [variant; 8];
    let config_digest = format!("sha256:{:x}", Sha256::digest(config));
    let weights_digest = format!("sha256:{:x}", Sha256::digest(weights));
    let checkpoint = canonical_input_digest(
        &json!({"config_digest":config_digest,"weights_digest":weights_digest}),
    );
    let adapter = json!({"checkpoint_digest":checkpoint,"config_digest":config_digest,"weights_digest":weights_digest});
    let base = "a".repeat(64);
    let engine = json!({"mlx":"0.29.3","mlx_lm":"0.29.1"});
    let binding = json!({"company_id":company,"dataset_digest":manifest["dataset_digest"],
        "manifest_digest":canonical_input_digest(manifest),"base_digest":format!("sha256:{base}"),
        "ontology_digest":manifest["ontology"]["digest"],"train_shard_digest":manifest["train"]["digest"]});
    let training = json!({"schema":"hsm.company_os.local_lora_training.v1","engine":engine,"binding":binding,
        "settings":{"max_seq_length":128,"seed":42,"steps":2,"learning_rate":0.001},
        "examples":manifest["train"]["count"],"adapter":adapter});
    let evaluation = json!({"schema":"hsm.company_os.local_lora_evaluation.v1","engine":engine,"binding":binding,
        "training_receipt_digest":canonical_input_digest(&training),"adapter":adapter,
        "held_out_shard_digest":manifest["held_out"]["digest"],"scorer":"completion_token_mean_cross_entropy",
        "examples":manifest["held_out"]["count"],"tokens":7,"base_loss":2.0,"adapter_loss":1.0});
    let staged = root
        .join("tenants")
        .join(company.to_string())
        .join("checkpoints")
        .join(checkpoint.strip_prefix("sha256:").unwrap());
    std::fs::create_dir_all(&staged).unwrap();
    std::fs::create_dir_all(root.join("bases").join(base)).unwrap();
    std::fs::write(
        staged.join("training_receipt.json"),
        serde_json::to_vec(&training).unwrap(),
    )
    .unwrap();
    std::fs::write(
        staged.join("evaluation.json"),
        serde_json::to_vec(&evaluation).unwrap(),
    )
    .unwrap();
    std::fs::write(staged.join("adapter_config.json"), config).unwrap();
    std::fs::write(staged.join("adapters.safetensors"), weights).unwrap();
    checkpoint
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn release_head_requires_exact_human_approval_and_rolls_back_to_prior_checkpoint(
    pool: PgPool,
) {
    let _env = pinned_transport_env().await;
    let root = tempfile::tempdir().unwrap();
    let _root_env = ReleaseRootEnv::set(root.path());
    let TrainingFixture {
        app,
        company_id,
        agent,
        owner,
        train,
        held,
        rule,
        ..
    } = training_fixture(&pool).await;
    let path = format!("/api/company/companies/{company_id}/model-training");
    let datasets = format!("{path}/datasets");
    let (status, dataset) = call(
        &app,
        "POST",
        &datasets,
        &agent,
        json!({"curation_ids":[train,held],"world_definition_names":[rule]}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "propose fixture dataset: {dataset}"
    );
    let dataset_id = dataset["dataset_id"].as_str().unwrap();
    let manifest = &dataset["manifest"];
    let (status, review) = call(&app, "POST", &format!("{datasets}/{dataset_id}/review"), &owner,
        json!({"expected_dataset_digest":manifest["dataset_digest"],"decision":"approve","note":"Approve synthetic training inputs."})).await;
    assert_eq!(status, StatusCode::OK, "approve fixture dataset: {review}");

    let mut candidates = Vec::new();
    for variant in [1, 2] {
        let checkpoint = stage_synthetic_receipts(root.path(), company_id, manifest, variant);
        let (status, candidate) = call(
            &app,
            "POST",
            &format!("{path}/releases"),
            &agent,
            json!({"dataset_id":dataset_id,"checkpoint_digest":checkpoint}),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "propose release {variant}: {candidate}"
        );
        assert_eq!(candidate["evidence"]["checkpoint_digest"], checkpoint);
        candidates.push((
            candidate["release_id"].as_str().unwrap().to_owned(),
            candidate["evidence_digest"].clone(),
            checkpoint,
        ));
    }
    let (a, a_evidence, a_checkpoint) = &candidates[0];
    let (b, b_evidence, b_checkpoint) = &candidates[1];
    let first = json!({"expected_active_release_id":null,"expected_evidence_digest":a_evidence,"note":"Approve starting release."});
    let (status, review) = call(
        &app,
        "POST",
        &format!("{path}/releases/{a}/activate"),
        &agent,
        first.clone(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "agent may propose and must be refused activation: {review}"
    );
    let (status, review) = call(
        &app,
        "POST",
        &format!("{path}/releases/{a}/activate"),
        &owner,
        first,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "activate first release: {review}");
    assert_eq!(review["sequence"], 1);

    let mut second = json!({"expected_active_release_id":a,"expected_evidence_digest":b_evidence,"note":"Approve candidate two."});
    let (status, response) = call(
        &app,
        "POST",
        &format!("{path}/releases/{b}/rollback"),
        &owner,
        second.clone(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "rollback to an unserved candidate: {response}"
    );
    second["expected_active_release_id"] = Value::Null;
    let (status, response) = call(
        &app,
        "POST",
        &format!("{path}/releases/{b}/activate"),
        &owner,
        second.clone(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "stale expected head: {response}"
    );
    second["expected_active_release_id"] = json!(a);
    let adapter_path = root
        .path()
        .join("tenants")
        .join(company_id.to_string())
        .join("checkpoints")
        .join(b_checkpoint.strip_prefix("sha256:").unwrap())
        .join("adapters.safetensors");
    std::fs::write(&adapter_path, [9; 8]).unwrap();
    let (status, response) = call(
        &app,
        "POST",
        &format!("{path}/releases/{b}/activate"),
        &owner,
        second.clone(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "changed adapter must not activate: {response}"
    );
    assert_eq!(
        response["reason_code"],
        "local_release_artifact_digest_mismatch"
    );
    std::fs::write(adapter_path, [2; 8]).unwrap();
    let (status, response) = call(
        &app,
        "POST",
        &format!("{path}/releases/{b}/activate"),
        &owner,
        second,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "activate second release: {response}"
    );
    assert_eq!(response["checkpoint_digest"], b_checkpoint.as_str());
    assert_eq!(response["sequence"], 2);

    let rollback = json!({"expected_active_release_id":b,"expected_evidence_digest":a_evidence,"note":"Restore the observed first release."});
    let (status, response) = call(
        &app,
        "POST",
        &format!("{path}/releases/{a}/rollback"),
        &owner,
        rollback,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "roll back: {response}");
    assert_eq!(response["checkpoint_digest"], a_checkpoint.as_str());
    let (status, active) = call(
        &app,
        "GET",
        &format!("{path}/active-release"),
        &owner,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "load release head: {active}");
    assert_eq!(active["active"]["head"]["release_id"], a.as_str());
    assert_eq!(active["active"]["head"]["sequence"], 3);
    let kinds: Vec<String> = sqlx::query_scalar(
        "SELECT kind FROM company_model_release_events WHERE company_id=$1 ORDER BY sequence",
    )
    .bind(company_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(kinds, ["activate", "activate", "rollback"]);
    let refused: Vec<String> = sqlx::query_scalar(
        "SELECT payload->>'reason' FROM governance_events WHERE company_id=$1 AND action='local_model_release_refused' AND subject_id=$2",
    ).bind(company_id).bind(b).fetch_all(&pool).await.unwrap();
    assert!(refused
        .iter()
        .any(|reason| reason == "local_release_head_changed"));
    assert!(refused
        .iter()
        .any(|reason| reason == "local_release_artifact_digest_mismatch"));
}
