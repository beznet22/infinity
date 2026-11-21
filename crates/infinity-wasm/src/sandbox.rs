//! Browser-facing embedded sandbox host.

use std::path::PathBuf;
use std::sync::Arc;

use rap_protocol::ThreadId;
use sandbox_core::executor::{ExecRequest, SandboxExecutor as _};
use sandbox_core::sandbox::SandboxBackend as _;
use sandbox_core::types::{RepoState, SandboxMode};
use sandbox_embedded::dispatch::Shell;
use sandbox_embedded::fs::{MemoryFs, SandboxFs};
use sandbox_embedded::snapshot::SnapshotLimits;
use sandbox_embedded::{EmbeddedBackend, EmbeddedExecutor, opfs};
use wasm_bindgen::prelude::*;

fn js_error(error: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&error.to_string())
}

/// Data-derived sandbox capabilities, before opening a workspace.
#[wasm_bindgen]
pub fn sandbox_capabilities() -> Result<JsValue, JsValue> {
    serde_wasm_bindgen::to_value(&serde_json::json!({
        "backend": sandbox_embedded::BACKEND_ID,
        "has_code_runtime": sandbox_embedded::has_code_runtime(),
        "code_runtime_isolation": sandbox_embedded::CODE_RUNTIME_ISOLATION,
        "supported_commands": Shell::supported(),
    }))
    .map_err(js_error)
}

/// One browser workspace backed by OPFS and the embedded sandbox.
#[wasm_bindgen]
pub struct BrowserSandbox {
    workspace: String,
    root: String,
    state: RepoState,
    fs: Arc<MemoryFs>,
    executor: EmbeddedExecutor,
    backend: EmbeddedBackend,
}

#[wasm_bindgen]
impl BrowserSandbox {
    /// Restore (or create) one namespaced browser workspace.
    #[wasm_bindgen]
    pub async fn open(workspace: String) -> Result<BrowserSandbox, JsValue> {
        let limits = SnapshotLimits::default();
        let snapshot = opfs::with_workspace_lock(&workspace, async {
            opfs::read_workspace_with_limits(&workspace, limits).await
        })
        .await
        .map_err(js_error)?;
        let mut memory = MemoryFs::new();
        if let Some(snapshot) = snapshot {
            memory.restore(&snapshot).map_err(js_error)?;
        }
        let fs = Arc::new(memory);
        let root = format!("{}/{}", sandbox_embedded::SANDBOX_ROOT, workspace);
        let state = RepoState {
            group_id: ThreadId::from(workspace.clone()),
            remote_uri: sandbox_embedded::SANDBOX_ROOT.to_owned(),
            bookmark: format!("sandbox-{workspace}"),
            mode: SandboxMode::Direct,
            sandbox_path: None,
            write_orig_granted: true,
            write_path_grants: Default::default(),
            root_thread_id: None,
        };
        let backend = EmbeddedBackend::new(fs.clone() as Arc<dyn SandboxFs>);
        let sandbox = backend.create_sandbox(&state).await.map_err(js_error)?;
        if sandbox.to_string_lossy() != root {
            return Err(js_error("sandbox root does not match workspace"));
        }
        let executor = EmbeddedExecutor::with_cwd(fs.clone() as Arc<dyn SandboxFs>, root.clone());
        Ok(Self {
            workspace,
            root,
            state,
            fs,
            executor,
            backend,
        })
    }

    #[wasm_bindgen(getter)]
    pub fn workspace(&self) -> String {
        self.workspace.clone()
    }

    #[wasm_bindgen(getter)]
    pub fn root(&self) -> String {
        self.root.clone()
    }

    /// Capabilities derived from this actual build.
    #[wasm_bindgen]
    pub fn capabilities(&self) -> Result<JsValue, JsValue> {
        sandbox_capabilities()
    }

    /// Run one shell line through the embedded executor.
    #[wasm_bindgen]
    pub fn run_command(&self, line: String) -> Result<JsValue, JsValue> {
        let output = self.executor.shell().run(&line);
        serde_wasm_bindgen::to_value(&serde_json::json!({
            "status": output.status,
            "stdout": output.stdout,
            "stderr": output.stderr,
        }))
        .map_err(js_error)
    }

    /// Read a file relative to the workspace root.
    #[wasm_bindgen]
    pub async fn read_file(&self, path: String) -> Result<Vec<u8>, JsValue> {
        self.executor.read_file(&path).await.map_err(js_error)
    }

    /// Replace a file relative to the workspace root.
    #[wasm_bindgen]
    pub async fn write_file(&self, path: String, contents: Vec<u8>) -> Result<(), JsValue> {
        self.executor
            .write_file(&path, &contents)
            .await
            .map_err(js_error)
    }

    /// Create a file, refusing an existing one.
    #[wasm_bindgen]
    pub async fn create_file(&self, path: String, contents: Vec<u8>) -> Result<(), JsValue> {
        self.backend
            .create_file(&PathBuf::from(&self.root), &path, &contents)
            .await
            .map_err(js_error)
    }

    /// Search the workspace with the embedded grep.
    #[wasm_bindgen]
    pub async fn grep(
        &self,
        pattern: String,
        path: String,
        include: Option<String>,
    ) -> Result<String, JsValue> {
        self.backend
            .grep(
                &PathBuf::from(&self.root),
                &pattern,
                &path,
                include.as_deref(),
            )
            .await
            .map_err(js_error)
    }

    /// Diff the workspace against its creation baseline.
    #[wasm_bindgen]
    pub async fn diff_files(&self) -> Result<JsValue, JsValue> {
        let changed = self
            .backend
            .diff_files(&PathBuf::from(&self.root), &self.state)
            .await
            .map_err(js_error)?;
        serde_wasm_bindgen::to_value(&changed).map_err(js_error)
    }

    /// Execute JavaScript through the embedded runtime when compiled in.
    #[wasm_bindgen]
    pub fn execute_code(&self, source: String) -> Result<JsValue, JsValue> {
        #[cfg(feature = "js")]
        {
            let output = sandbox_embedded::js::execute(
                self.fs.clone() as Arc<dyn SandboxFs>,
                &self.root,
                &source,
                sandbox_embedded::js::RuntimeLimits::default(),
            )
            .map_err(js_error)?;
            return serde_wasm_bindgen::to_value(&serde_json::json!({
                "value": output.value,
                "transcript": output.transcript,
            }))
            .map_err(js_error);
        }
        #[cfg(not(feature = "js"))]
        {
            let _ = source;
            Err(js_error(
                "execute_code is unavailable: this browser build omits the JavaScript runtime",
            ))
        }
    }

    /// Persist dirty workspace files through the incremental OPFS store.
    #[wasm_bindgen]
    pub async fn persist(&self) -> Result<JsValue, JsValue> {
        let commit =
            opfs::write_incremental_workspace(&self.workspace, &self.fs, SnapshotLimits::default())
                .await
                .map_err(js_error)?;
        serde_wasm_bindgen::to_value(&serde_json::json!({
            "generation": commit.generation,
            "written_files": commit.written_files,
            "reused_files": commit.reused_files,
            "deleted_files": commit.deleted_files,
        }))
        .map_err(js_error)
    }

    /// Read the origin's approximate storage budget and persistence state.
    #[wasm_bindgen]
    pub async fn storage_health(&self) -> Result<JsValue, JsValue> {
        let health = opfs::storage_health().await.map_err(js_error)?;
        serde_wasm_bindgen::to_value(&serde_json::json!({
            "usage": health.usage,
            "quota": health.quota,
            "persisted": health.persisted,
        }))
        .map_err(js_error)
    }

    /// Ask the host browser for best-effort persistent storage.
    #[wasm_bindgen]
    pub async fn request_persistence(&self) -> Result<bool, JsValue> {
        opfs::request_persistence().await.map_err(js_error)
    }

    /// Remove this workspace's persisted state.
    #[wasm_bindgen]
    pub async fn clear(&self) -> Result<(), JsValue> {
        opfs::clear_workspace(&self.workspace)
            .await
            .map_err(js_error)
    }
}

impl BrowserSandbox {
    /// Execute an argv request through the executor trait.
    pub async fn run_argv(
        &self,
        argv: Vec<String>,
    ) -> Result<sandbox_core::executor::ExecOutput, JsValue> {
        let request = ExecRequest::new(argv);
        self.executor.run(request).await.map_err(js_error)
    }
}
