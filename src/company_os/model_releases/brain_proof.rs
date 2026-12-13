//! Train temporary local adapters and exercise the release API as real principals.
use crate::company_os::http_ops::centralized_mutation_admission_tests::training_dataset_http_tests::call;
use axum::{http::StatusCode,Router};
use hsm_api_contract::extension::canonical_input_digest as digest;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub(in crate::company_os) struct ReleaseRootEnv(Option<std::ffi::OsString>);

impl ReleaseRootEnv {
    const KEY: &str = "HSM_COMPANY_MODEL_RELEASE_ROOT";

    pub(in crate::company_os) fn set(path: &Path) -> Self {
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

fn run(base: &Path, root: &Path, mode: &str, args: &[&str]) -> String {
    let out = std::process::Command::new("/usr/bin/sandbox-exec")
        .current_dir(root)
        .args(["-p", "(version 1) (allow default) (deny network*)"])
        .arg(std::env::var_os("HSM_COMPANY_MODEL_RELEASE_PYTHON").unwrap())
        .args(["-I", "-B"])
        .arg(std::env::var_os("HSM_COMPANY_MODEL_RELEASE_RUNNER").unwrap())
        .arg(mode)
        .arg("--base")
        .arg(base)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{mode}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().into()
}

pub(in crate::company_os) async fn exercise(
    app: &Router,
    agent: &str,
    human: &str,
    ds: Uuid,
    manifest: Value,
    train: Value,
    held: Value,
) {
    let base = PathBuf::from(std::env::var_os("HSM_BRAIN_PROOF_BASE").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let company: Uuid = serde_json::from_value(manifest["company_id"].clone()).unwrap();
    for (name, data) in [
        ("manifest.json", &manifest),
        ("train.json", &train),
        ("held.json", &held),
    ] {
        std::fs::write(root.join(name), serde_json::to_vec(data).unwrap()).unwrap();
    }
    let md = digest(&manifest);
    let bd = run(&base, root, "base-digest", &[]);
    let read = |path: &str| -> Value {
        serde_json::from_slice(&std::fs::read(root.join(path)).unwrap()).unwrap()
    };
    let _env = ReleaseRootEnv::set(root);
    let api = format!("/api/company/companies/{company}/model-training");
    let staged = root.join("bases").join(bd.strip_prefix("sha256:").unwrap());
    std::fs::create_dir_all(&staged).unwrap();
    for entry in std::fs::read_dir(&base).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_file() {
            std::fs::copy(entry.path(), staged.join(entry.file_name())).unwrap();
        }
    }
    let mut releases = Vec::new();
    for (name, steps) in [("a", "24"), ("b", "32")] {
        run(
            &base,
            root,
            "train",
            &[
                "--manifest",
                "manifest.json",
                "--manifest-digest",
                &md,
                "--base-digest",
                &bd,
                "--shard",
                "train.json",
                "--steps",
                steps,
                "--output",
                name,
            ],
        );
        for (mode, file) in [
            ("evaluate", "evaluation"),
            ("evaluate-outcomes", "outcomes"),
        ] {
            run(
                &base,
                root,
                mode,
                &[
                    "--manifest",
                    "manifest.json",
                    "--manifest-digest",
                    &md,
                    "--base-digest",
                    &bd,
                    "--shard",
                    "held.json",
                    "--adapter-dir",
                    name,
                    "--output",
                    &format!("{name}/{file}.json"),
                ],
            );
        }
        let train = read(&format!("{name}/training_receipt.json"));
        let eval = read(&format!("{name}/evaluation.json"));
        let cp = train["adapter"]["checkpoint_digest"].as_str().unwrap();
        let outcomes = read(&format!("{name}/outcomes.json"));
        assert_eq!(outcomes["held_out_shard_digest"], held["digest"]);
        assert_eq!(outcomes["checkpoint_digest"], cp);
        assert_eq!(outcomes["examples"], 2);
        assert_eq!(outcomes["independent_groups"], 2);
        assert_eq!(outcomes["adapter_groups_exact"], 2);
        assert_eq!(outcomes["regressions"], 0);
        assert_eq!(outcomes["release_authority"], "none");
        eprintln!(
            "Synthetic holdout {name}: base {}/2, tuned {}/2",
            outcomes["base_exact"], outcomes["adapter_exact"]
        );
        let dest = root
            .join("tenants")
            .join(company.to_string())
            .join("checkpoints")
            .join(cp.strip_prefix("sha256:").unwrap());
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::fs::rename(root.join(name), dest).unwrap();
        let (status, candidate) = call(
            app,
            "POST",
            &format!("{api}/releases"),
            agent,
            json!({"dataset_id":ds,"checkpoint_digest":cp}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "release proposal: {candidate}");
        assert_eq!(candidate["evidence"]["checkpoint_digest"], cp);
        assert_eq!(candidate["evidence"]["held_out_examples"], 2);
        println!(
            "checkpoint {name}: held-out loss {} -> {}",
            eval["base_loss"], eval["adapter_loss"]
        );
        releases.push(candidate);
    }

    let mut expected = Value::Null;
    for (seq, kind, index) in [(1, "activate", 0), (2, "activate", 1), (3, "rollback", 0)] {
        let candidate = &releases[index];
        let id = candidate["release_id"].as_str().unwrap();
        let path = format!("{api}/releases/{id}/{kind}");
        let review = json!({"expected_active_release_id":expected,"expected_evidence_digest":candidate["evidence_digest"],"note":"Reviewed both maintenance classifications."});
        if seq == 1 {
            let (status, denied) = call(app, "POST", &path, agent, review.clone()).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "agent activation: {denied}");
        }
        let (status, result) = call(app, "POST", &path, human, review).await;
        assert_eq!(status, StatusCode::OK, "{kind}: {result}");
        assert_eq!(result["sequence"], seq);
        let checkpoint = &candidate["evidence"]["checkpoint_digest"];
        assert_eq!(&result["checkpoint_digest"], checkpoint);
        for case in held["content"]["examples"].as_array().unwrap() {
            let (status, output) = call(
                app,
                "POST",
                &format!("{api}/inference"),
                agent,
                json!({"prompt":case["prompt"],"conditions":case["conditions"],"max_tokens":20}),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{kind} inference: {output}");
            assert_eq!(output["release_id"], id);
            assert_eq!(output["release_sequence"], seq);
            assert_eq!(&output["checkpoint_digest"], checkpoint);
            assert_eq!(
                output["answer"].as_str().unwrap().trim(),
                case["completion"].as_str().unwrap()
            );
        }
        println!(
            "Verified {kind} sequence {seq} with both held-out answers, checkpoint {checkpoint}"
        );
        expected = json!(id);
    }
}
