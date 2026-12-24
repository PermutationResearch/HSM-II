//! Synthetic Trace2Skill persistence fixture; never reads an operator world.

use std::{env, fs, io::Write, path::PathBuf, process::Command};

use anyhow::{ensure, Context};
use hyper_stigmergy::{
    embedded_graph_store::{EmbeddedGraphStore, EMBEDDED_GRAPH_STORE_FILE},
    skill::{SkillBank, SkillCuration},
    trace2skill::MergedTraceSkill,
    HyperStigmergicMorphogenesis,
};

struct RestoreDirectory(PathBuf);

impl Drop for RestoreDirectory {
    fn drop(&mut self) {
        if let Err(error) = env::set_current_dir(&self.0) {
            eprintln!("restore fixture working directory: {error}");
        }
    }
}

#[test]
fn synthetic_world_bootstrap_and_trace2skill_apply_persist() -> anyhow::Result<()> {
    // The public store API is cwd-relative. This integration-test binary has
    // one test, and the owned directory guard restores cwd on every return.
    ensure!(
        env::var_os("HSMII_LADYBUG_PATH").is_none_or(|path| path.is_empty()),
        "synthetic fixture refuses a configured operator Ladybug path"
    );
    let original = env::current_dir()?;
    let export = env::var_os("HSM_SMOKE_WORLD_FIXTURE_OUT")
        .map(PathBuf::from)
        .map(|path| {
            if path.is_absolute() {
                path
            } else {
                original.join(path)
            }
        });
    let directory = tempfile::tempdir()?;
    let _restore = RestoreDirectory(original);
    env::set_current_dir(directory.path())?;

    // Zero agents avoids randomized drives; timestamps are intentionally not
    // compared. The fixture is semantically reproducible, not a frozen blob.
    let world = HyperStigmergicMorphogenesis::new(0);
    // Every new world starts with the built-in seed skills and nothing else.
    let seeded = SkillBank::new_with_seeds();
    let seeds = seeded.total_skills();
    assert_eq!(
        world.skill_bank.total_skills(),
        seeds,
        "fixture starts with the seed skills only"
    );
    let general_seeds = seeded.general_skills.len();
    assert!(
        EmbeddedGraphStore::save_world(&world, None)? > 0,
        "synthetic World bootstrap must persist bytes"
    );
    let initial = fs::read(EMBEDDED_GRAPH_STORE_FILE)?;
    let (loaded, _) = EmbeddedGraphStore::load_world()?;
    assert_eq!(
        loaded.agents.len(),
        0,
        "reloaded fixture has no synthetic agents"
    );
    assert_eq!(
        loaded.skill_bank.total_skills(),
        seeds,
        "bootstrap reload adds no skill"
    );

    let proposal_text = include_str!("fixtures/ci-smoke/trace2skill-proposal.json");
    let proposal: MergedTraceSkill = serde_json::from_str(proposal_text)?;
    let proposal_path = directory.path().join("proposal.json");
    fs::write(&proposal_path, proposal_text)?;
    let output = Command::new(env!("CARGO_BIN_EXE_hsm_trace2skill"))
        .args(["apply", "--merged"])
        .arg(&proposal_path)
        .current_dir(directory.path())
        .env("HSMII_HOME", directory.path())
        .env_remove("HSMII_LADYBUG_PATH")
        .env("HSMII_LADYBUG_PRIMARY", "0")
        .output()
        .context("run the actual Trace2Skill apply CLI")?;
    assert!(
        output.status.success(),
        "Trace2Skill apply failed: status={} stdout={} stderr={}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let (persisted, _) = EmbeddedGraphStore::load_world()?;
    assert_eq!(
        persisted.skill_bank.total_skills(),
        seeds + 1,
        "apply persisted one skill"
    );
    assert_eq!(
        persisted.skill_bank.general_skills.len(),
        general_seeds + 1,
        "the applied skill is a general skill"
    );
    let skill = persisted
        .skill_bank
        .general_skills
        .last()
        .context("persisted skill")?;
    assert_eq!(
        skill.title, proposal.title,
        "persisted title survives reload"
    );
    assert_eq!(
        skill.principle, proposal.principle,
        "persisted principle survives reload"
    );
    assert!(
        matches!(&skill.curation, SkillCuration::Proposed { source_description, .. }
            if source_description == "trace2skill:ci-smoke-trajectory-1"),
        "persisted proposal must retain the synthetic trajectory provenance"
    );

    // Only this newly constructed, successfully round-tripped initial world
    // can be exported, and an existing destination is never overwritten.
    if let Some(path) = export {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .with_context(|| format!("create synthetic fixture {}", path.display()))?;
        file.write_all(&initial)?;
        file.flush()?;
    }
    Ok(())
}
