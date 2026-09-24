//! Lightweight state migration runner for runtime artifacts.

use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::Result;

pub type MigrationFn = fn(&Path) -> Result<()>;

pub struct Migration {
    pub id: &'static str,
    pub run: MigrationFn,
}

pub struct MigrationRunner {
    state_dir: PathBuf,
    marker_path: PathBuf,
    migrations: Vec<Migration>,
}

impl MigrationRunner {
    pub fn new(state_dir: PathBuf) -> Self {
        let marker_path = state_dir.join("applied_migrations.json");
        Self {
            state_dir,
            marker_path,
            migrations: Vec::new(),
        }
    }

    pub fn register(mut self, migration: Migration) -> Self {
        self.migrations.push(migration);
        self
    }

    pub fn run_pending(&self) -> Result<Vec<String>> {
        fs::create_dir_all(&self.state_dir)?;
        let mut applied = self.load_applied()?;
        let mut ran = Vec::new();
        for m in &self.migrations {
            if applied.contains(m.id) {
                continue;
            }
            (m.run)(&self.state_dir)?;
            applied.insert(m.id.to_string());
            self.save_applied(&applied)?;
            ran.push(m.id.to_string());
        }
        Ok(ran)
    }

    fn load_applied(&self) -> Result<BTreeSet<String>> {
        if !self.marker_path.exists() {
            return Ok(BTreeSet::new());
        }
        let raw = fs::read_to_string(&self.marker_path)?;
        let v: Vec<String> = serde_json::from_str(&raw)?;
        Ok(v.into_iter().collect())
    }

    fn save_applied(&self, applied: &BTreeSet<String>) -> Result<()> {
        let v: Vec<String> = applied.iter().cloned().collect();
        let mut staged = tempfile::NamedTempFile::new_in(&self.state_dir)?;
        staged.write_all(&serde_json::to_vec_pretty(&v)?)?;
        staged.as_file().sync_all()?;
        staged
            .persist(&self.marker_path)
            .map_err(|error| error.error)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first(state_dir: &Path) -> Result<()> {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(state_dir.join("first-ran"))?;
        Ok(())
    }

    fn fail(_state_dir: &Path) -> Result<()> {
        anyhow::bail!("second migration failed")
    }

    #[test]
    fn successful_migration_remains_recorded_when_later_migration_fails() {
        let dir = tempfile::tempdir().expect("migration directory");
        let runner = MigrationRunner::new(dir.path().to_path_buf())
            .register(Migration {
                id: "first",
                run: first,
            })
            .register(Migration {
                id: "second",
                run: fail,
            });
        assert!(runner
            .run_pending()
            .expect_err("second migration fails")
            .to_string()
            .contains("second migration failed"));
        assert!(runner
            .run_pending()
            .expect_err("second migration still fails")
            .to_string()
            .contains("second migration failed"));
    }
}
