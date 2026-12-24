#![allow(dead_code)] // each test binary uses a different part

use anyhow::{bail, Result};
use company_os_code_index::embed::Embedder;
use company_os_code_index::store::Store;
use std::cell::Cell;
use std::fs;
use std::path::PathBuf;
use tempfile::TempDir;

/// A checkout and an index file in a private directory.
pub struct Fixture {
    pub dir: TempDir,
    pub root: PathBuf,
}

impl Fixture {
    pub fn new(files: &[(&str, &str)]) -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("checkout");
        fs::create_dir(&root).unwrap();
        let fixture = Fixture { dir, root };
        for (path, text) in files {
            fixture.write(path, text);
        }
        fixture
    }

    pub fn write(&self, path: &str, text: &str) {
        let path = self.root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    pub fn db(&self) -> PathBuf {
        self.dir.path().join("index.sqlite")
    }

    pub fn store(&self) -> Store {
        Store::open(&self.db()).unwrap()
    }
}

/// Stands in for the local model: direction depends on which of a few topics
/// a text mentions, so "greeting" finds "hello" without sharing a word.
#[derive(Default)]
pub struct FakeEmbedder {
    pub texts: Cell<usize>,
    pub fail_after: Option<usize>,
}

impl Embedder for FakeEmbedder {
    fn space(&self) -> String {
        "fake".into()
    }

    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        if self
            .fail_after
            .is_some_and(|limit| self.texts.get() + texts.len() > limit)
        {
            bail!("model stopped");
        }
        self.texts.set(self.texts.get() + texts.len());
        const TOPICS: [&[&str]; 2] = [&["hello", "greeting"], &["invoice", "billing"]];
        Ok(texts
            .iter()
            .map(|text| {
                let mut vector = vec![0.01f32];
                vector.extend(TOPICS.iter().map(|topic| {
                    f32::from(u8::from(topic.iter().any(|word| text.contains(word))))
                }));
                vector
            })
            .collect())
    }
}
