//! Contract parity with `sandbox-local`, driven through the same RAP surface.
//!
//! These tests aim at the same HTTP endpoints and the same `RapInvocation`
//! shape as `sandbox-local/tests/*`, but against `EmbeddedBackend`.
//!
//! **What they can and cannot prove.** `sandbox-core`'s RAP file handlers route
//! through backend capability methods when the backend supplies them, so these
//! tests exercise the real HTTP protocol and the real scoped workspace. File
//! contents, search, lifecycle, persistence, and staging are asserted here;
//! lower-level behaviour remains covered by the crate's unit tests.

use std::sync::Arc;

use sandbox_embedded::fs::SandboxFs;
use sandbox_embedded::{EmbeddedBackend, EmbeddedMetadataStore};

mod harness;

use harness::Sandbox;

fn repo_state(thread: &str) -> sandbox_core::types::RepoState {
    sandbox_core::types::RepoState {
        group_id: sandbox_core::ThreadId::from(thread.to_owned()),
        remote_uri: sandbox_embedded::SANDBOX_ROOT.to_owned(),
        bookmark: String::new(),
        mode: sandbox_core::types::SandboxMode::Direct,
        sandbox_path: None,
        write_orig_granted: true,
        write_path_grants: Default::default(),
        root_thread_id: None,
    }
}

/// `execute_command` is a stated refusal, not a failure mid-command: this
/// backend reports `supports_spawn() == false`, and the route consults it.
///
/// This is the opposite of what `sandbox-local/tests/execute_command.rs`
/// asserts, and that is the point: a host must not offer a shell it cannot run.
#[tokio::test]
async fn execute_command_is_refused_with_a_reason() {
    let mut sandbox = Sandbox::start().await;
    let result = sandbox
        .invoke(
            "execute_command",
            serde_json::json!({ "command": "echo hi" }),
        )
        .await;
    let text = result.text.unwrap_or_default();
    assert!(
        text.contains("in-process"),
        "the refusal must name the reason, got: {text}"
    );
}

/// The refusal above is derived from a declared capability, not a string.
#[test]
fn the_backend_declares_that_it_cannot_spawn() {
    use sandbox_core::sandbox::SandboxBackend as _;

    let dir = tempfile::tempdir().expect("tempdir");
    let fs: Arc<dyn SandboxFs> =
        Arc::new(sandbox_embedded::fs::CapFs::open(dir.path()).expect("open sandbox"));
    assert!(!EmbeddedBackend::new(fs).supports_spawn());
}

/// A sandbox is created keyed by thread and survives ordinary cleanup — the
/// cached-workspace lifecycle `sandbox-local` provides, expressed as a directory.
#[tokio::test]
async fn a_sandbox_survives_ordinary_cleanup_and_is_removed_permanently() {
    use sandbox_core::sandbox::SandboxBackend as _;

    let dir = tempfile::tempdir().expect("tempdir");
    let fs: Arc<dyn SandboxFs> =
        Arc::new(sandbox_embedded::fs::CapFs::open(dir.path()).expect("open sandbox"));
    let backend = EmbeddedBackend::new(Arc::clone(&fs));

    let path = backend
        .create_sandbox(&repo_state("t"))
        .await
        .expect("create");
    assert_eq!(path.to_string_lossy(), "/workspace/t");

    let root = sandbox_embedded::resolve(sandbox_embedded::SANDBOX_ROOT, "t").expect("resolve");
    assert!(fs.is_dir(&root), "create_sandbox must make the directory");

    backend.cleanup_sandbox(&path).await.expect("cleanup");
    assert!(
        fs.is_dir(&root),
        "ordinary cleanup must preserve the cached workspace"
    );
    backend
        .cleanup_sandbox_permanently(&sandbox_core::ThreadId::from("t".to_owned()))
        .await
        .expect("permanent cleanup");
    assert!(
        !fs.exists(&root),
        "permanent cleanup must remove the directory"
    );
}

/// State written by one store is readable by another over the same filesystem —
/// the reload path, and the property that makes this interchangeable with
/// `FileMetadataStore`.
#[tokio::test]
async fn metadata_survives_a_reopen() {
    use sandbox_core::metadata::MetadataStore as _;

    let dir = tempfile::tempdir().expect("tempdir");
    let fs: Arc<dyn SandboxFs> =
        Arc::new(sandbox_embedded::fs::CapFs::open(dir.path()).expect("open sandbox"));

    let mut state = repo_state("persisted");
    state.bookmark = "keep-me".to_owned();
    EmbeddedMetadataStore::new(Arc::clone(&fs))
        .put(&state)
        .await
        .expect("put");

    let loaded = EmbeddedMetadataStore::new(fs)
        .get(&sandbox_core::ThreadId::from("persisted".to_owned()))
        .await
        .expect("get")
        .expect("present");
    assert_eq!(loaded.bookmark, "keep-me");
}

/// `read_file` now goes through the backend, so it works with no host path.
#[tokio::test]
async fn read_file_returns_content_through_the_backend() {
    let mut sandbox = Sandbox::start().await;
    sandbox.write("notes.txt", b"hello from the sandbox\n");
    let result = sandbox
        .invoke("read_file", serde_json::json!({ "path": "notes.txt" }))
        .await;
    let text = result.text.unwrap_or_default();
    assert!(
        text.contains("hello from the sandbox"),
        "read_file must reach the backend's filesystem, got: {text}"
    );
}

/// `create_file` then `read_file` round-trips, entirely in memory.
#[tokio::test]
async fn create_file_then_read_it_back() {
    let mut sandbox = Sandbox::start().await;
    sandbox
        .invoke(
            "create_file",
            serde_json::json!({ "path": "made.txt", "content": "written\n" }),
        )
        .await;
    let result = sandbox
        .invoke("read_file", serde_json::json!({ "path": "made.txt" }))
        .await;
    assert!(
        result.text.unwrap_or_default().contains("written"),
        "a file created through RAP must be readable through RAP"
    );
}

/// `create_file` refuses to overwrite, as the host-directory path does.
#[tokio::test]
async fn create_file_refuses_an_existing_file() {
    let mut sandbox = Sandbox::start().await;
    sandbox.write("taken.txt", b"original");
    let result = sandbox
        .invoke(
            "create_file",
            serde_json::json!({ "path": "taken.txt", "content": "replacement" }),
        )
        .await;
    let text = result.text.unwrap_or_default();
    assert!(
        text.contains("already exists"),
        "an existing file must be refused, got: {text}"
    );
}

/// A symlink pointing outside the sandbox must not be followed by a write.
///
/// This is `sandbox-local/tests/write_escape.rs`'s concern, expressed against
/// this backend. A memory filesystem has no symlinks, so the equivalent
/// assertion is that `..` cannot escape — which is the same guard the
/// canonicalisation performs on a host directory.
#[cfg(not(target_family = "wasm"))]
#[test]
fn a_symlink_outside_the_sandbox_is_not_written_through() {
    use sandbox_embedded::fs::SandboxFs as _;

    let outside = tempfile::tempdir().expect("outside");
    let secret = outside.path().join("target.txt");
    std::fs::write(&secret, "original").expect("write target");

    let dir = tempfile::tempdir().expect("sandbox");
    let fs = sandbox_embedded::fs::CapFs::open(dir.path()).expect("open sandbox");

    // A symlink inside the sandbox pointing at the file outside it.
    std::os::unix::fs::symlink(&secret, dir.path().join("escape.txt")).expect("symlink");

    let resolved =
        sandbox_embedded::resolve(sandbox_embedded::SANDBOX_ROOT, "escape.txt").expect("resolve");

    // `cap-std` refuses to traverse a symlink out of its root, so the write
    // fails rather than landing on the file outside.
    let outcome = fs.write(&resolved, b"pwned");
    assert!(
        outcome.is_err() || std::fs::read_to_string(&secret).expect("read") == "original",
        "a write through an escaping symlink must not reach the file outside the sandbox"
    );
}

/// Two concurrent creates must not both succeed.
///
/// This is the atomicity the original `O_CREAT|O_EXCL` gave and an
/// `exists()`-then-`write()` pair does not: with a check-then-write, both
/// callers can pass the check and one silently overwrites the other. Here the
/// trait's `create_file` is used directly, so the assertion is about the
/// operation rather than about RAP plumbing.
#[cfg(not(target_family = "wasm"))]
#[test]
fn concurrent_creates_cannot_both_win() {
    let dir = tempfile::tempdir().expect("tempdir");
    let fs: Arc<dyn SandboxFs> =
        Arc::new(sandbox_embedded::fs::CapFs::open(dir.path()).expect("open"));

    // Two real threads on the same directory, so the check and the create in a
    // racy implementation genuinely interleave. A tokio task pair would not:
    // without an `.await` point between the check and the write, both run to
    // completion in sequence and the race never appears.
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let mut handles = Vec::new();
    for contents in [b"one".as_slice(), b"two".as_slice()] {
        let fs = Arc::clone(&fs);
        let barrier = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            let path = sandbox_embedded::resolve(sandbox_embedded::SANDBOX_ROOT, "race.txt")
                .expect("resolve");
            barrier.wait();
            fs.create_new(&path, contents)
        }));
    }

    let outcomes: Vec<_> = handles
        .into_iter()
        .map(|handle| handle.join().expect("thread"))
        .collect();
    let wins = outcomes.iter().filter(|outcome| outcome.is_ok()).count();
    assert_eq!(
        wins, 1,
        "exactly one create must succeed, got {wins}: {outcomes:?}"
    );
}

/// The RAP surface answers a missing file with a typed error rather than a
/// panic. A panic here would mean a host crashing on a model's file read.
#[tokio::test]
async fn read_file_fails_cleanly_when_the_file_is_absent() {
    let mut sandbox = Sandbox::start().await;
    let result = sandbox
        .invoke("read_file", serde_json::json!({ "path": "anything.txt" }))
        .await;
    let text = result.text.unwrap_or_default();
    assert!(
        text.starts_with("Error:"),
        "a missing host path must be a reported error, got: {text}"
    );
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_commits_and_copies_survive_a_reopen() {
    use sandbox_embedded::fs::SandboxFs as _;

    let dir = tempfile::tempdir().expect("bug: durable fixture");
    let path = sandbox_embedded::resolve(sandbox_embedded::SANDBOX_ROOT, "durable.bin")
        .expect("bug: resolve durable path");
    let copied = sandbox_embedded::resolve(sandbox_embedded::SANDBOX_ROOT, "copied.bin")
        .expect("bug: resolve copied path");
    let contents: Vec<u8> = (0..2 * 1024 * 1024).map(|index| index as u8).collect();
    {
        let fs = sandbox_embedded::fs::CapFs::open(dir.path()).expect("bug: open durable sandbox");
        fs.write(&path, &contents).expect("bug: write durable file");
        fs.commit(&path).expect("bug: commit durable file");
        fs.copy(&path, &copied).expect("bug: copy durable file");
        fs.commit(&copied).expect("bug: commit copied file");
    }

    let reopened =
        sandbox_embedded::fs::CapFs::open(dir.path()).expect("bug: reopen durable sandbox");
    assert_eq!(
        reopened.read(&path).expect("bug: read durable file"),
        contents
    );
    assert_eq!(
        reopened.read(&copied).expect("bug: read copied file"),
        contents
    );
    reopened
        .write(&copied, b"still writable")
        .expect("bug: atomic replacements must remain writable");
}

#[cfg(all(feature = "vcs", not(target_family = "wasm")))]
#[test]
fn git_commits_only_staged_paths() {
    use sandbox_embedded::SandboxFs as _;

    fn git(fs: &dyn SandboxFs, args: &[&str]) -> sandbox_embedded::dispatch::CommandOutput {
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        sandbox_embedded::vcs::git(fs, sandbox_embedded::SANDBOX_ROOT, &args)
    }

    let dir = tempfile::tempdir().expect("bug: git staging fixture");
    let fs =
        Arc::new(sandbox_embedded::fs::CapFs::open(dir.path()).expect("bug: open staging sandbox"));
    let a = sandbox_embedded::resolve(sandbox_embedded::SANDBOX_ROOT, "a.txt").expect("bug: a");
    let b = sandbox_embedded::resolve(sandbox_embedded::SANDBOX_ROOT, "b.txt").expect("bug: b");
    let c = sandbox_embedded::resolve(sandbox_embedded::SANDBOX_ROOT, "c.txt").expect("bug: c");
    fs.write(&a, b"first a\n").expect("bug: write a");
    fs.write(&b, b"first b\n").expect("bug: write b");
    assert!(git(fs.as_ref(), &["init"]).success());
    assert!(!git(fs.as_ref(), &["commit", "-m", "empty"]).success());
    assert!(git(fs.as_ref(), &["add", "a.txt"]).success());
    assert!(git(fs.as_ref(), &["commit", "-m", "first"]).success());

    let git_tree = || {
        let output = std::process::Command::new("git")
            .args(["--no-pager", "ls-tree", "-r", "--name-only", "HEAD"])
            .current_dir(dir.path())
            .output()
            .expect("bug: run git ls-tree");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).expect("bug: tree names are UTF-8")
    };
    assert_eq!(git_tree(), "a.txt\n");

    let git_status = || {
        let output = std::process::Command::new("git")
            .args(["--no-pager", "status", "--short"])
            .current_dir(dir.path())
            .output()
            .expect("bug: run git status");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).expect("bug: status is UTF-8")
    };
    assert_eq!(git_status(), "?? b.txt\n");

    fs.write(&a, b"second a\n").expect("bug: edit a");
    assert_eq!(git_status(), " M a.txt\n?? b.txt\n");
    assert!(git(fs.as_ref(), &["add", "a.txt"]).success());
    assert_eq!(git_status(), "M  a.txt\n?? b.txt\n");

    fs.write(&b, b"second b\n").expect("bug: edit b");
    fs.write(&c, b"untracked c\n").expect("bug: write c");
    assert!(git(fs.as_ref(), &["add", "a.txt", "b.txt"]).success());
    assert!(git(fs.as_ref(), &["commit", "-m", "second"]).success());
    assert_eq!(git_tree(), "a.txt\nb.txt\n");
}

/// A commit contains the blob that was staged, not whatever is in the working
/// copy at commit time.
#[cfg(all(feature = "vcs", not(target_family = "wasm")))]
#[test]
fn git_commits_the_staged_blob_not_later_edits() {
    use sandbox_embedded::SandboxFs as _;

    fn git(fs: &dyn SandboxFs, args: &[&str]) -> sandbox_embedded::dispatch::CommandOutput {
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        sandbox_embedded::vcs::git(fs, sandbox_embedded::SANDBOX_ROOT, &args)
    }

    let dir = tempfile::tempdir().expect("bug: staged blob fixture");
    let fs = sandbox_embedded::fs::CapFs::open(dir.path()).expect("bug: open sandbox");
    let path =
        sandbox_embedded::resolve(sandbox_embedded::SANDBOX_ROOT, "a.txt").expect("bug: path");
    fs.write(&path, b"staged\n").expect("bug: write staged");
    assert!(git(&fs, &["init"]).success());
    assert!(git(&fs, &["add", "a.txt"]).success());
    fs.write(&path, b"working\n").expect("bug: write working");
    assert!(git(&fs, &["commit", "-m", "staged"]).success());

    let show = std::process::Command::new("git")
        .args(["--no-pager", "show", "HEAD:a.txt"])
        .current_dir(dir.path())
        .output()
        .expect("bug: run git show");
    assert!(
        show.status.success(),
        "{}",
        String::from_utf8_lossy(&show.stderr)
    );
    assert_eq!(show.stdout, b"staged\n");
}

/// What this crate writes must be readable by real `git`.
///
/// This is the assertion that separates a real object store from a private
/// format with git-shaped filenames. It runs the actual `git` binary against a
/// sandbox written by `ObjectStore`, so if the framing, the zlib stream or the
/// ref layout is wrong, it fails here rather than on a user's machine.
#[cfg(all(feature = "vcs", not(target_family = "wasm")))]
#[test]
fn real_git_reads_what_the_object_store_wrote() {
    use sandbox_embedded::vcs::ObjectStore;
    use sandbox_embedded::vcs::commit::{Signature, write_commit, write_tree_for};

    let dir = tempfile::tempdir().expect("tempdir");
    let fs = sandbox_embedded::fs::CapFs::open(dir.path()).expect("open sandbox");
    use sandbox_embedded::fs::SandboxFs as _;
    fs.write(
        &sandbox_embedded::resolve(sandbox_embedded::SANDBOX_ROOT, "a.txt").expect("resolve"),
        b"hello\n",
    )
    .expect("write");

    let root = sandbox_embedded::resolve(sandbox_embedded::SANDBOX_ROOT, ".").expect("resolve");
    let store = ObjectStore::init(&fs, &root).expect("init");
    let tree = write_tree_for(&store, &fs, &root, true).expect("tree");
    let commit = write_commit(
        &store,
        tree,
        Vec::new(),
        "from the sandbox",
        &Signature::default(),
    )
    .expect("commit");
    store.set_ref("refs/heads/main", commit).expect("set ref");

    // Real git, on the real directory.
    let output = std::process::Command::new("git")
        .args(["--no-pager", "log", "--format=%s", "main"])
        .current_dir(dir.path())
        .output()
        .expect("run git");

    assert!(
        output.status.success(),
        "git could not read the store: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "from the sandbox",
        "git must see the commit message the sandbox wrote"
    );
}
