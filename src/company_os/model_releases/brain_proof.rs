//! Optional MLX portion of the maintenance workflow. All identities here
//! are synthetic. HTTP permission tests exercise real principal admission.
use super::{evidence, runtime, store};
use hsm_api_contract::extension::canonical_input_digest as digest;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use uuid::Uuid;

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
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    ds: Uuid,
    manifest: Value,
    train: Value,
    held: Value,
    rules: Value,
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
    let mut ids = Vec::<Uuid>::new();
    for (name, steps) in [("a", "3"), ("b", "6")] {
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
        run(
            &base,
            root,
            "evaluate",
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
                &format!("{name}/evaluation.json"),
            ],
        );
        let train = read(&format!("{name}/training_receipt.json"));
        let eval = read(&format!("{name}/evaluation.json"));
        let cp = train["adapter"]["checkpoint_digest"].as_str().unwrap();
        let ev = evidence::verify(&train, &eval, &manifest, company, cp).unwrap();
        println!(
            "checkpoint {name}: held-out loss {} -> {}",
            ev.base_loss, ev.adapter_loss
        );
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_model_releases
                (company_id,dataset_id,checkpoint_digest,evidence_digest,evidence,proposed_by)
             VALUES($1,$2,$3,$4,$5,'fixture') RETURNING id",
        )
        .bind(company)
        .bind(ds)
        .bind(cp)
        .bind(digest(&json!(ev)))
        .bind(sqlx::types::Json(&ev))
        .fetch_one(&mut **tx)
        .await
        .unwrap();
        ids.push(id);
    }
    let mut expected = None;
    let human = Uuid::new_v4();
    for (kind, id) in [
        ("activate", ids[0]),
        ("activate", ids[1]),
        ("rollback", ids[0]),
    ] {
        let head = store::head_tx(tx, company).await.unwrap();
        let (seq, prev) = store::next_position(head.as_ref(), expected, id).unwrap();
        if kind == "rollback" {
            assert!(store::has_served_tx(tx, company, id).await.unwrap());
        }
        sqlx::query(
            "INSERT INTO company_model_release_events
                (company_id,sequence,kind,release_id,previous_release_id,
                 decision_by,decision_membership_id,note)
             VALUES($1,$2,$3,$4,$5,$6,$7,'fixture transition')",
        )
        .bind(company)
        .bind(seq)
        .bind(kind)
        .bind(id)
        .bind(prev)
        .bind(format!("human-membership:{human}"))
        .bind(human)
        .execute(&mut **tx)
        .await
        .unwrap();
        let next = store::head_tx(tx, company).await.unwrap().unwrap();
        assert_eq!(next.release_id, id);
        assert_eq!(next.sequence, seq);
        expected = Some(id);
    }
    let rel = store::load_tx(tx, company, expected.unwrap())
        .await
        .unwrap();

    let input = runtime::InferenceInput {
        prompt: "Classify an announced maintenance window.",
        conditions: &[],
        rules: &rules,
    };
    let answer = runtime::generate(
        &base,
        &rel.evidence.base_digest,
        &root.join("a"),
        &rel.checkpoint_digest,
        &input,
        20,
    )
    .await
    .unwrap();
    assert_eq!(answer.checkpoint_digest, rel.checkpoint_digest);
    assert!(!answer.answer.is_empty());
    println!(
        "Verified rollback inference with checkpoint {}",
        answer.checkpoint_digest
    );
}
