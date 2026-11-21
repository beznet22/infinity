//! `MetadataStore` over the sandbox filesystem.
//!
//! `sandbox-local` persists each group's [`RepoState`] as
//! `{base}/{group_id}.json` through `std::fs`. This does the same thing through
//! [`SandboxFs`], so the on-disk shape is identical and a state written by one
//! backend can be read by the other.

use std::sync::Arc;

use async_trait::async_trait;
use sandbox_core::error::SandboxError;
use sandbox_core::metadata::MetadataStore;
use sandbox_core::types::RepoState;

use crate::fs::{SandboxFs, SandboxPath, resolve};

/// Where metadata lives, relative to the sandbox root.
const METADATA_DIR: &str = ".infinity/metadata";

/// A metadata store backed by the sandbox filesystem.
pub struct EmbeddedMetadataStore {
    fs: Arc<dyn SandboxFs>,
}

impl EmbeddedMetadataStore {
    /// Create a store writing under `.infinity/metadata`.
    pub fn new(fs: Arc<dyn SandboxFs>) -> Self {
        Self { fs }
    }

    fn path_for(&self, group_id: &str) -> Result<SandboxPath, SandboxError> {
        resolve(
            crate::fs::SANDBOX_ROOT,
            &format!("{METADATA_DIR}/{group_id}.json"),
        )
    }
}

#[async_trait]
impl MetadataStore for EmbeddedMetadataStore {
    async fn get(
        &self,
        group_id: &sandbox_core::ThreadId<str>,
    ) -> Result<Option<RepoState>, SandboxError> {
        let path = self.path_for(group_id.as_ref())?;
        let read_path = path.clone();
        let fs = Arc::clone(&self.fs);
        let bytes = crate::blocking::run(move || {
            if fs.exists(&read_path) {
                fs.read(&read_path).map(Some)
            } else {
                Ok(None)
            }
        })
        .await?;
        let Some(bytes) = bytes else {
            return Ok(None);
        };
        let state = serde_json::from_slice(&bytes).map_err(|error| {
            SandboxError::MetadataError(format!("cannot parse {}: {error}", path.as_virtual()))
        })?;
        Ok(Some(state))
    }

    async fn put(&self, state: &RepoState) -> Result<(), SandboxError> {
        let path = self.path_for(state.group_id.as_ref())?;
        let bytes = serde_json::to_vec_pretty(state)
            .map_err(|error| SandboxError::MetadataError(format!("cannot serialize: {error}")))?;
        let fs = Arc::clone(&self.fs);
        crate::blocking::run(move || fs.write(&path, &bytes)).await
    }

    async fn delete(&self, group_id: &sandbox_core::ThreadId<str>) -> Result<(), SandboxError> {
        let path = self.path_for(group_id.as_ref())?;
        let fs = Arc::clone(&self.fs);
        crate::blocking::run(move || {
            if fs.exists(&path) {
                fs.remove(&path)?;
            }
            Ok(())
        })
        .await
    }

    async fn list_all(&self) -> Result<Vec<RepoState>, SandboxError> {
        let dir = resolve(crate::fs::SANDBOX_ROOT, METADATA_DIR)?;
        let fs = Arc::clone(&self.fs);
        crate::blocking::run(move || {
            if !fs.exists(&dir) {
                return Ok(Vec::new());
            }
            let mut states = Vec::new();
            for entry in fs.list(&dir)? {
                if entry.is_dir || !entry.name.ends_with(".json") {
                    continue;
                }
                let path = resolve(&dir.as_virtual(), &entry.name)?;
                let bytes = fs.read(&path).map_err(|error| {
                    SandboxError::MetadataError(format!(
                        "cannot read {}: {error}",
                        path.as_virtual()
                    ))
                })?;
                let state = serde_json::from_slice(&bytes).map_err(|error| {
                    SandboxError::MetadataError(format!(
                        "cannot parse {}: {error}",
                        path.as_virtual()
                    ))
                })?;
                states.push(state);
            }
            Ok(states)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::tests_support::{at, memory};
    use sandbox_core::types::SandboxMode;

    fn state(thread: &str) -> RepoState {
        RepoState {
            group_id: sandbox_core::ThreadId::from(thread.to_owned()),
            remote_uri: "/workspace".to_owned(),
            bookmark: "sandbox".to_owned(),
            mode: SandboxMode::Direct,
            sandbox_path: None,
            write_orig_granted: false,
            write_path_grants: Default::default(),
            root_thread_id: None,
        }
    }

    #[tokio::test]
    async fn a_state_survives_a_round_trip() {
        let (fs, _dir) = memory();
        let shared: Arc<dyn SandboxFs> = Arc::from(fs);
        let store = EmbeddedMetadataStore::new(Arc::clone(&shared));
        store.put(&state("t1")).await.expect("put");

        // A second store over the same filesystem is the reload path.
        let reopened = EmbeddedMetadataStore::new(shared);
        let loaded = reopened
            .get(&sandbox_core::ThreadId::from("t1".to_owned()))
            .await
            .expect("get")
            .expect("present");
        assert_eq!(loaded.bookmark, "sandbox");
    }

    #[tokio::test]
    async fn a_missing_state_is_none_not_an_error() {
        let (fs, _dir) = memory();
        let store = EmbeddedMetadataStore::new(Arc::from(fs));
        let loaded = store
            .get(&sandbox_core::ThreadId::from("absent".to_owned()))
            .await
            .expect("get");
        assert!(loaded.is_none());
    }

    #[tokio::test]
    async fn delete_removes_the_entry() {
        let (fs, _dir) = memory();
        let store = EmbeddedMetadataStore::new(Arc::from(fs));
        store.put(&state("t2")).await.expect("put");
        store
            .delete(&sandbox_core::ThreadId::from("t2".to_owned()))
            .await
            .expect("delete");
        assert!(
            store
                .get(&sandbox_core::ThreadId::from("t2".to_owned()))
                .await
                .expect("get")
                .is_none()
        );
    }

    #[tokio::test]
    async fn list_all_reports_corrupt_metadata_instead_of_skipping_it() {
        let (fs, _dir) = memory();
        let shared: Arc<dyn SandboxFs> = Arc::from(fs);
        let store = EmbeddedMetadataStore::new(Arc::clone(&shared));
        store.put(&state("good")).await.expect("put");
        shared
            .write(&at(".infinity/metadata/corrupt.json"), b"{not json")
            .expect("write corrupt metadata");
        let error = store
            .list_all()
            .await
            .expect_err("corrupt metadata was silently skipped");
        assert!(error.to_string().contains("corrupt.json"), "{error}");
    }

    #[tokio::test]
    async fn list_all_finds_every_state() {
        let (fs, _dir) = memory();
        let store = EmbeddedMetadataStore::new(Arc::from(fs));
        store.put(&state("a")).await.expect("put");
        store.put(&state("b")).await.expect("put");
        assert_eq!(store.list_all().await.expect("list").len(), 2);
    }
}
