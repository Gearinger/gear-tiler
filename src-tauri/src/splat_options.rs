use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SplatOptions {
    pub chunk_size: usize,
    pub leaf_size: usize,
    pub lod_sample_size: usize,
}

impl Default for SplatOptions {
    fn default() -> Self {
        Self {
            chunk_size: 100_000,
            leaf_size: 25_000,
            lod_sample_size: 8_192,
        }
    }
}

impl SplatOptions {
    pub fn validate(&self) -> Result<(), String> {
        if !(1_000..=1_000_000).contains(&self.chunk_size)
            || !(100..=self.chunk_size).contains(&self.leaf_size)
            || !(100..=self.leaf_size).contains(&self.lod_sample_size)
        {
            return Err(
                "3DGS 分块范围为 1000–1000000，叶节点与采样数量须依次递减且不少于 100。".into(),
            );
        }
        Ok(())
    }
}
