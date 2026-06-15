//! Content-addressed asset store.
//!
//! For the history to be a *truly* reproducible script, `load_image` must not
//! depend on a fragile filesystem path. Instead we hash the bytes (blake3) and
//! reference the asset by digest. Replaying the history resolves digests against
//! this store and is bit-identical.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use crate::error::{EditError, Result};

/// A handle like `blake3:abcd...`.
pub type AssetId = String;

#[derive(Clone, Default)]
pub struct AssetStore {
    inner: Arc<RwLock<Inner>>,
}

#[derive(Default)]
struct Inner {
    /// In-memory cache of asset bytes by digest.
    blobs: HashMap<AssetId, Vec<u8>>,
    /// Optional directory where blobs are persisted as `<hash>.bin`.
    dir: Option<PathBuf>,
}

impl AssetStore {
    pub fn in_memory() -> Self {
        AssetStore::default()
    }

    /// A store backed by a directory; blobs are written and read from disk.
    pub fn on_disk(dir: impl Into<PathBuf>) -> Result<Self> {
        let dir = dir.into();
        std::fs::create_dir_all(&dir)?;
        Ok(AssetStore {
            inner: Arc::new(RwLock::new(Inner { blobs: HashMap::new(), dir: Some(dir) })),
        })
    }

    /// Store bytes, returning the content-addressed id.
    pub fn put(&self, bytes: Vec<u8>) -> Result<AssetId> {
        let hash = blake3::hash(&bytes);
        let id = format!("blake3:{}", hash.to_hex());
        let mut inner = self.inner.write().unwrap();
        if let Some(dir) = &inner.dir {
            let path = dir.join(format!("{}.bin", &hash.to_hex()[..]));
            if !path.exists() {
                std::fs::write(&path, &bytes)?;
            }
        }
        inner.blobs.insert(id.clone(), bytes);
        Ok(id)
    }

    /// Load a file from disk into the store and return its id.
    pub fn put_path(&self, path: impl AsRef<Path>) -> Result<AssetId> {
        let bytes = std::fs::read(path.as_ref())?;
        self.put(bytes)
    }

    pub fn get(&self, id: &str) -> Result<Vec<u8>> {
        let inner = self.inner.read().unwrap();
        if let Some(bytes) = inner.blobs.get(id) {
            return Ok(bytes.clone());
        }
        if let (Some(dir), Some(hex)) = (&inner.dir, id.strip_prefix("blake3:")) {
            let path = dir.join(format!("{}.bin", hex));
            if path.exists() {
                return Ok(std::fs::read(path)?);
            }
        }
        Err(EditError::asset_not_found(id))
    }
}
