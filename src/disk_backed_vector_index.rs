use std::collections::HashMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DiskBackedVectorIndex {
    pub dim: usize,
    pub path: String,
    pub vectors: HashMap<usize, Vec<f32>>,
}

impl DiskBackedVectorIndex {
    pub fn open(path: impl Into<String>, dim: usize) -> anyhow::Result<Self> {
        let path = path.into();
        if Path::new(&path).exists() {
            let bytes = fs::read(&path)?;
            let index: DiskBackedVectorIndex = bincode::deserialize(&bytes)?;
            Ok(index)
        } else {
            Ok(Self {
                dim,
                path,
                vectors: HashMap::new(),
            })
        }
    }

    pub fn insert(&mut self, id: usize, vector: Vec<f32>) {
        if vector.len() == self.dim && vector.iter().all(|value| value.is_finite()) {
            self.vectors.insert(id, normalize(vector));
        }
    }

    pub fn persist(&self) -> anyhow::Result<()> {
        let bytes = bincode::serialize(self)?;
        fs::write(&self.path, bytes)?;
        Ok(())
    }

    pub fn search(&self, query: &[f32], k: usize) -> Vec<(usize, f32)> {
        if query.len() != self.dim || !query.iter().all(|value| value.is_finite()) {
            return Vec::new();
        }
        let query = normalize(query.to_vec());
        let mut scores: Vec<(usize, f32)> = self
            .vectors
            .iter()
            .map(|(&id, vec)| (id, cosine_similarity(&query, vec)))
            .filter(|(_, score)| score.is_finite())
            .collect();
        scores.sort_by(|a, b| b.1.total_cmp(&a.1));
        scores.into_iter().take(k).collect()
    }
}

fn normalize(vector: Vec<f32>) -> Vec<f32> {
    if !vector.iter().all(|value| value.is_finite()) {
        return vec![0.0; vector.len()];
    }
    let norm = vector.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm == 0.0 || !norm.is_finite() {
        vector
    } else {
        vector.iter().map(|x| x / norm).collect()
    }
}

fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len()
        || a.is_empty()
        || !a.iter().all(|value| value.is_finite())
        || !b.iter().all(|value| value.is_finite())
    {
        return 0.0;
    }
    let dot: f32 = a.iter().zip(b.iter()).map(|(x, y)| x * y).sum();
    let norm_a: f32 = a.iter().map(|x| x * x).sum::<f32>().sqrt();
    let norm_b: f32 = b.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm_a == 0.0 || norm_b == 0.0 || !norm_a.is_finite() || !norm_b.is_finite() {
        return 0.0;
    }
    let similarity = dot / (norm_a * norm_b);
    if similarity.is_finite() {
        similarity
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_index_searches_vectors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.bin");
        let path = path.to_string_lossy().to_string();
        let mut index = DiskBackedVectorIndex::open(&path, 3).unwrap();
        index.insert(1, vec![1.0, 0.0, 0.0]);
        index.insert(2, vec![0.0, 1.0, 0.0]);
        let results = index.search(&[1.0, 0.0, 0.0], 1);
        assert_eq!(results[0].0, 1);
        let _ = index.persist();
    }

    #[test]
    fn rejects_non_finite_vectors_without_panicking() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.bin");
        let path = path.to_string_lossy().to_string();
        let mut index = DiskBackedVectorIndex::open(&path, 3).unwrap();

        index.insert(1, vec![1.0, 0.0, 0.0]);
        index.insert(2, vec![f32::NAN, 0.0, 0.0]);

        assert_eq!(index.vectors.len(), 1);
        assert!(index.search(&[f32::INFINITY, 0.0, 0.0], 1).is_empty());
        let results = index.search(&[1.0, 0.0, 0.0], 10);
        assert_eq!(results, vec![(1, 1.0)]);
    }
}
