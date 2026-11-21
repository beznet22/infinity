//! The RAP test harness, mirroring `sandbox-local/tests/common.rs`.
//!
//! Same shape on purpose: a server on an OS-assigned port, a callback channel,
//! and an `invoke` that posts a `RapInvocation` and waits for the tool result.
//! If this file and `sandbox-local`'s ever disagree about the protocol, the
//! parity claim is wrong and these tests stop meaning anything.

#![allow(dead_code, reason = "not every test uses every helper")]

use std::sync::Arc;

use rap_protocol::{RapCallback, RapInvocation, RapToolResult};
use sandbox_core::callback::PlainCallbackClient;
use sandbox_core::server::build_router;
use sandbox_embedded::fs::SandboxFs;
use sandbox_embedded::{EmbeddedBackend, EmbeddedMetadataStore};

/// A running RAP server over an embedded sandbox.
pub struct Sandbox {
    server_url: String,
    callback_url: String,
    rx: tokio::sync::mpsc::UnboundedReceiver<RapCallback>,
    group: String,
    backend: Arc<EmbeddedBackend>,
    _tracker: sandbox_core::server::TaskTracker,
    server_task: tokio::task::JoinHandle<()>,
    callback_task: tokio::task::JoinHandle<()>,
    _dir: tempfile::TempDir,
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        self.server_task.abort();
        self.callback_task.abort();
    }
}

impl Sandbox {
    /// Start a server and seed the sandbox state that `read_file` and the
    /// other handlers require.
    ///
    /// `sandbox-local`'s tests get this state from `clone_repo`. There is no
    /// repository to clone here, so the state is written directly through the
    /// same `EmbeddedMetadataStore` the server reads from. That is the one
    /// place this harness differs, and it differs because the backend does.
    pub async fn start() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let fs = sandbox_embedded::fs::CapFs::open(dir.path()).expect("open sandbox");
        let fs: Arc<dyn SandboxFs> = Arc::new(fs);
        let backend = Arc::new(EmbeddedBackend::new(Arc::clone(&fs)));
        let metadata = EmbeddedMetadataStore::new(Arc::clone(&fs));

        let group = "parity-thread".to_owned();
        let state = sandbox_core::types::RepoState {
            group_id: sandbox_core::ThreadId::from(group.clone()),
            remote_uri: sandbox_embedded::SANDBOX_ROOT.to_owned(),
            bookmark: String::new(),
            mode: sandbox_core::types::SandboxMode::Direct,
            sandbox_path: None,
            // `Direct` mode prompts before a write. A test has nobody to
            // answer, so the grant is pre-set — the same state a person's
            // "always allow" produces.
            write_orig_granted: true,
            write_path_grants: Default::default(),
            root_thread_id: None,
        };
        sandbox_core::metadata::MetadataStore::put(&metadata, &state)
            .await
            .expect("put repo state");

        let (app, tracker) = build_router(
            EmbeddedBackendRef(Arc::clone(&backend)),
            metadata,
            PlainCallbackClient::new(),
            false,
            None,
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server_task = tokio::spawn(async move {
            axum::serve(listener, app)
                .await
                .expect("bug: RAP test server");
        });

        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let (callback_listener, callback_url) =
            rap_client::callback_server::bind_callback_listener()
                .await
                .expect("bug: bind callback listener");
        let callback_task = rap_client::callback_server::start_callback_server_on(
            callback_listener,
            move |callback| {
                let tx = tx.clone();
                async move {
                    tx.send(callback).expect("bug: callback channel closed");
                }
            },
        );

        Self {
            server_url: format!("http://127.0.0.1:{port}"),
            callback_url,
            rx,
            group,
            backend,
            _tracker: tracker,
            server_task,
            callback_task,
            _dir: dir,
        }
    }

    /// Write a file into the sandbox the server is reading from.
    pub fn write(&self, path: &str, contents: &[u8]) {
        let path = format!("{}/{path}", self.group);
        let resolved =
            sandbox_embedded::resolve(sandbox_embedded::SANDBOX_ROOT, &path).expect("resolve path");
        self.backend.fs().write(&resolved, contents).expect("write");
    }

    /// POST an invocation and return its tool result.
    pub async fn invoke(&mut self, operation: &str, arguments: serde_json::Value) -> RapToolResult {
        let invocation = RapInvocation {
            operation: operation.to_owned(),
            arguments,
            id: format!("call-{operation}").into(),
            call_id: None,
            callback_url: self.callback_url.clone(),
            group_id: self.group.clone().into(),
            user_id: None,
            thread_ancestors: None,
        };

        reqwest::Client::new()
            .post(format!("{}/invoke", self.server_url))
            .json(&invocation)
            .send()
            .await
            .expect("send invoke");

        loop {
            let callback = tokio::time::timeout(std::time::Duration::from_secs(10), self.rx.recv())
                .await
                .expect("timed out waiting for a callback")
                .expect("channel closed");

            match callback {
                RapCallback::ToolResult(result) => return result,
                RapCallback::ViewUpdate(_) => continue,
                _ => continue,
            }
        }
    }
}

/// `build_router` takes the backend by value, so a handle is needed to keep a
/// reference for the test's own writes. `EmbeddedBackend` holds `Arc`s, so
/// this is a thin clone rather than shared mutable state.
struct EmbeddedBackendRef(Arc<EmbeddedBackend>);

impl std::ops::Deref for EmbeddedBackendRef {
    type Target = EmbeddedBackend;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[async_trait::async_trait]
impl sandbox_core::sandbox::SandboxBackend for EmbeddedBackendRef {
    async fn create_sandbox(
        &self,
        state: &sandbox_core::types::RepoState,
    ) -> Result<std::path::PathBuf, sandbox_core::error::SandboxError> {
        self.0.create_sandbox(state).await
    }

    fn supports_spawn(&self) -> bool {
        false
    }

    fn requires_ripgrep(&self) -> bool {
        false
    }

    fn publishes_on_push(&self) -> bool {
        false
    }

    /// Not a host directory: escapes are refused by `fs::resolve`, not by
    /// canonicalising.
    fn requires_host_directory(&self) -> bool {
        false
    }

    async fn read_file(
        &self,
        dir: &std::path::Path,
        path: &str,
    ) -> Result<Vec<u8>, sandbox_core::error::SandboxError> {
        self.0.read_file(dir, path).await
    }

    async fn write_file(
        &self,
        dir: &std::path::Path,
        path: &str,
        contents: &[u8],
    ) -> Result<(), sandbox_core::error::SandboxError> {
        self.0.write_file(dir, path, contents).await
    }

    async fn file_exists(&self, dir: &std::path::Path, path: &str) -> bool {
        self.0.file_exists(dir, path).await
    }

    async fn create_file(
        &self,
        dir: &std::path::Path,
        path: &str,
        contents: &[u8],
    ) -> Result<(), sandbox_core::error::SandboxError> {
        self.0.create_file(dir, path, contents).await
    }

    async fn grep(
        &self,
        dir: &std::path::Path,
        pattern: &str,
        path: &str,
        include: Option<&str>,
    ) -> Result<String, sandbox_core::error::SandboxError> {
        self.0.grep(dir, pattern, path, include).await
    }

    async fn push_sandbox(
        &self,
        dir: &std::path::Path,
        group: &sandbox_core::ThreadId<str>,
        description: Option<&str>,
    ) -> Result<(), sandbox_core::error::SandboxError> {
        self.0.push_sandbox(dir, group, description).await
    }

    async fn cleanup_sandbox(
        &self,
        dir: &std::path::Path,
    ) -> Result<(), sandbox_core::error::SandboxError> {
        self.0.cleanup_sandbox(dir).await
    }

    async fn cleanup_sandbox_permanently(
        &self,
        group: &sandbox_core::ThreadId<str>,
    ) -> Result<(), sandbox_core::error::SandboxError> {
        self.0.cleanup_sandbox_permanently(group).await
    }

    async fn detect_mode(
        &self,
        ctx: &sandbox_core::sandbox::CloneContext<'_>,
    ) -> Result<Option<sandbox_core::sandbox::ModeInit>, sandbox_core::error::SandboxError> {
        self.0.detect_mode(ctx).await
    }

    async fn init_direct(&self, repo: &str) -> Result<String, sandbox_core::error::SandboxError> {
        self.0.init_direct(repo).await
    }

    async fn diff_files(
        &self,
        dir: &std::path::Path,
        state: &sandbox_core::types::RepoState,
    ) -> Result<Vec<sandbox_core::types::ChangedFile>, sandbox_core::error::SandboxError> {
        self.0.diff_files(dir, state).await
    }
}

/// A 1x1 transparent PNG, the same fixture `sandbox-local/tests/read_file_image.rs`
/// uses.
pub fn pixel_png() -> Vec<u8> {
    const BASE64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
    decode_base64(BASE64)
}

/// Minimal base64 decode for the fixture, so the harness needs no extra crate.
fn decode_base64(input: &str) -> Vec<u8> {
    fn value(byte: u8) -> Option<u8> {
        match byte {
            b'A'..=b'Z' => Some(byte - b'A'),
            b'a'..=b'z' => Some(byte - b'a' + 26),
            b'0'..=b'9' => Some(byte - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let mut out = Vec::new();
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for byte in input.bytes() {
        let Some(v) = value(byte) else { continue };
        buffer = (buffer << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    out
}
