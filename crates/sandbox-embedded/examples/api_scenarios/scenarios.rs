use crate::report::{Report, require};
use rap_protocol::DisplaySegment;
use sandbox_core::ThreadId;
use sandbox_core::executor::{ExecRequest, SandboxExecutor as _};
use sandbox_core::metadata::MetadataStore as _;
use sandbox_core::sandbox::{CloneContext, SandboxBackend as _};
use sandbox_core::types::{RepoState, SandboxMode};
use sandbox_embedded::dispatch::Shell;
use sandbox_embedded::fs::{SANDBOX_ROOT, SandboxFs, resolve};
use sandbox_embedded::{
    EmbeddedBackend, EmbeddedExecutor, EmbeddedMetadataStore, Snapshot, SnapshotFile,
};
use std::path::Path;
use std::sync::Arc;

const BASE_SCENARIOS: usize = 10;

pub fn expected_for_phase(phase: &str) -> usize {
    expected(phase, true)
}

#[cfg(target_family = "wasm")]
pub fn expected_core_for_phase(phase: &str) -> usize {
    expected(phase, false)
}

fn expected(phase: &str, include_opfs: bool) -> usize {
    if phase == "verify" {
        return 1;
    }
    BASE_SCENARIOS
        + usize::from(include_opfs)
        + usize::from(cfg!(feature = "js"))
        + usize::from(cfg!(feature = "vcs"))
}

pub async fn run(fs: Arc<dyn SandboxFs>, phase: &str) -> Report {
    run_with_options(fs, phase, true).await
}

#[cfg(target_family = "wasm")]
pub async fn run_core(fs: Arc<dyn SandboxFs>, phase: &str) -> Report {
    run_with_options(fs, phase, false).await
}

async fn run_with_options(fs: Arc<dyn SandboxFs>, phase: &str, include_opfs: bool) -> Report {
    let mut report = Report::new(phase);
    if phase == "verify" {
        #[cfg(not(target_family = "wasm"))]
        report.check("restart_persistence", || {
            let path = resolve(SANDBOX_ROOT, "persist/restart.txt").map_err(error)?;
            let bytes = fs.read(&path).map_err(error)?;
            require(bytes == b"survived restart", "restart payload differs")?;
            Ok("persist/restart.txt survived a separate process invocation".to_owned())
        });
        #[cfg(target_family = "wasm")]
        report
            .check_async("restart_persistence", async {
                let path = resolve(SANDBOX_ROOT, "persist/restart.txt").map_err(error)?;
                let bytes = fs.read(&path).map_err(error)?;
                require(bytes == b"survived restart", "reload payload differs")?;
                sandbox_embedded::opfs::clear().await.map_err(error)?;
                Ok(
                    "OPFS snapshot survived an actual worker/page reload and was cleared"
                        .to_owned(),
                )
            })
            .await;
        return report;
    }

    fs.write(
        &at("persist/restart.txt").expect("static restart fixture path"),
        b"survived restart",
    )
    .map_err(error)
    .expect("write restart persistence fixture");

    report.check("public_identity", || {
        require(
            sandbox_embedded::BACKEND_ID == "embedded",
            "unexpected backend id",
        )?;
        require(
            sandbox_embedded::has_code_runtime() == cfg!(feature = "js"),
            "code-runtime capability does not follow the js feature",
        )?;
        require(
            sandbox_embedded::CODE_RUNTIME_ISOLATION == "cooperative-trusted-code",
            "code-runtime isolation contract changed without updating the capability",
        )?;
        Ok(format!(
            "backend={} has_code_runtime={} isolation={} supported_commands={}",
            sandbox_embedded::BACKEND_ID,
            sandbox_embedded::has_code_runtime(),
            sandbox_embedded::CODE_RUNTIME_ISOLATION,
            Shell::supported().len()
        ))
    });

    report.check("path_contract", path_contract);
    report.check("filesystem_contract", || filesystem_contract(fs.as_ref()));

    report.check("shell_workflow", || {
        fs.write(&at("shell/notes.txt")?, b"apple\nbanana\napricot\n").map_err(error)?;
        let mut shell = Shell::with_cwd(fs.as_ref(), "/workspace/shell");
        let output = shell.run("echo 'draft; v1' > notes.txt && echo 'second line' >> notes.txt && cat notes.txt | head -n 1");
        require(output.success(), output.stderr)?;
        require(output.stdout == "draft; v1\n", output.stdout)?;
        let output = shell.run("cd /workspace/shell");
        require(output.success(), output.stderr)?;
        require(shell.cwd() == "/workspace/shell", shell.cwd())?;
        require(shell.resolve("notes.txt").map_err(error)?.as_virtual() == "/workspace/shell/notes.txt", "shell resolution")?;
        let wget = shell.run("wget https://example.com");
        require(!wget.success() && wget.stderr.contains("no process spawning"), wget.stderr)?;
        Ok("quoting, truncate/append, pipelines, virtual cd, resolve, and unavailable-program refusal".to_owned())
    });

    report.check("shell_command_surface", || {
        shell_command_surface(fs.as_ref())
    });

    report.check_async("executor_contract", async {
        let executor = EmbeddedExecutor::new(Arc::clone(&fs));
        executor.write_file("executor/nested/a.txt", b"alpha\nbeta\n").await.map_err(error)?;
        require(executor.read_file("executor/nested/a.txt").await.map_err(error)? == b"alpha\nbeta\n", "executor read/write")?;
        let output = executor.run(ExecRequest::new(["echo", "two words"])).await.map_err(error)?;
        require(output.success() && output.stdout_text() == "two words\n", output.stderr_text())?;
        let output = executor.run(ExecRequest::new(["cat", "a.txt"]).with_cwd("executor/nested")).await.map_err(error)?;
        require(output.success() && output.stdout == b"alpha\nbeta\n", output.stderr_text())?;
        require(executor.run(ExecRequest::new(["cat"]).with_stdin("ignored")).await.is_err(), "stdin was not refused")?;
        require(executor.run(ExecRequest::new(["echo", "x"]).with_env("KEY", "VALUE")).await.is_err(), "environment was not refused")?;
        require(executor.run(ExecRequest::new(["echo", "x"]).with_cwd("missing")).await.is_err(), "missing cwd was not refused")?;
        require(executor.read_file("../../etc/passwd").await.is_err(), "executor path escape")?;
        let segments = executor.read_segments("executor/nested/a.txt").map_err(error)?;
        require(matches!(&segments[0], DisplaySegment::Text(value) if value == "alpha\nbeta\n"), "executor text segments")?;
        let segments = executor.write_segments("executor/nested/a.txt", b"alpha\nBETA\n").map_err(error)?;
        require(matches!(&segments[0], DisplaySegment::Diff(content) if content.patch.contains("+BETA")), "executor diff segments")?;
        let segments = executor.write_segments("executor/nested/a.txt", b"alpha\nBETA\n").map_err(error)?;
        require(matches!(&segments[0], DisplaySegment::Text(value) if value == "No change."), "executor no-change result")?;
        require(Arc::ptr_eq(executor.fs(), &fs), "executor fs accessor")?;
        require(!executor.shell().run("pwd").stdout.is_empty(), "executor shell accessor")?;
        Ok("run/read/write/cwd/segments/accessors plus stdin/env/escape refusal".to_owned())
    }).await;

    report
        .check_async("backend_contract", backend_contract(Arc::clone(&fs)))
        .await;
    report
        .check_async("metadata_contract", metadata_contract(Arc::clone(&fs)))
        .await;

    report.check("snapshot_contract", || {
        let original = Snapshot {
            files: vec![
                SnapshotFile {
                    path: "a.txt".to_owned(),
                    bytes: b"one".to_vec(),
                },
                SnapshotFile {
                    path: "nested/b.bin".to_owned(),
                    bytes: vec![0, 1, 255],
                },
            ],
            directories: vec!["nested".to_owned()],
        };
        let encoded = original.encode().map_err(error)?;
        require(
            Snapshot::decode(&encoded).map_err(error)? == original,
            "snapshot round trip",
        )?;
        require(
            original.len() == 2 && !original.is_empty(),
            "snapshot lengths",
        )?;
        require(Snapshot::default().is_empty(), "empty snapshot")?;
        require(
            Snapshot::decode(&encoded[..encoded.len() - 1]).is_err(),
            "truncated snapshot accepted",
        )?;
        require(
            Snapshot::decode(b"not a snapshot").is_err(),
            "foreign snapshot accepted",
        )?;
        let captured = Snapshot::capture(fs.as_ref()).map_err(error)?;
        require(
            captured
                .files
                .windows(2)
                .all(|pair| pair[0].path <= pair[1].path),
            "capture is not sorted",
        )?;
        let recaptured = Snapshot::decode(&captured.encode().map_err(error)?).map_err(error)?;
        require(
            recaptured == captured,
            format!("capture round trip: captured={captured:?} decoded={recaptured:?}"),
        )?;
        #[cfg(target_family = "wasm")]
        {
            let mut memory = sandbox_embedded::fs::MemoryFs::new();
            memory.write(&at("keep.txt")?, b"keep me").map_err(error)?;
            let hostile = Snapshot {
                files: vec![
                    SnapshotFile {
                        path: "prefix.txt".to_owned(),
                        bytes: b"partial".to_vec(),
                    },
                    SnapshotFile {
                        path: "../escape.txt".to_owned(),
                        bytes: b"outside".to_vec(),
                    },
                ],
                directories: Vec::new(),
            };
            require(
                memory.restore(&hostile).is_err(),
                "hostile restore accepted",
            )?;
            require(
                memory.read(&at("keep.txt")?).map_err(error)? == b"keep me",
                "failed restore discarded the live workspace",
            )?;
        }
        Ok(format!(
            "manual and captured snapshots round-trip; captured_files={}",
            captured.len()
        ))
    });

    if include_opfs {
        #[cfg(not(target_family = "wasm"))]
        report
            .check_async("opfs_contract", async {
                require(
                    sandbox_embedded::opfs::SNAPSHOT_FILE == "sandbox-v1.snap",
                    "snapshot filename",
                )?;
                require(
                    sandbox_embedded::opfs::read().await.is_err(),
                    "native OPFS read unexpectedly succeeded",
                )?;
                require(
                    sandbox_embedded::opfs::write(&Snapshot::default())
                        .await
                        .is_err(),
                    "native OPFS write unexpectedly succeeded",
                )?;
                require(
                    sandbox_embedded::opfs::clear().await.is_err(),
                    "native OPFS clear unexpectedly succeeded",
                )?;
                Ok(
                    "native read/write/clear all return explicit unsupported-target errors"
                        .to_owned(),
                )
            })
            .await;

        #[cfg(target_family = "wasm")]
        report
            .check_async("opfs_contract", wasm_opfs_contract(Arc::clone(&fs)))
            .await;
    }

    report.check("segments_contract", || {
        use sandbox_embedded::segments::{ImageKind, base64, diff, read_segments, render_file};
        require(diff("a.txt", "same", "same").is_none(), "unchanged diff")?;
        require(matches!(diff("a.txt", "one\n", "two\n"), Some(DisplaySegment::Diff(_))), "changed diff")?;
        let fixtures: &[(&[u8], ImageKind, &str)] = &[
            (&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a], ImageKind::Png, "image/png"),
            (&[0xff, 0xd8, 0xff, 0], ImageKind::Jpeg, "image/jpeg"),
            (b"GIF89a", ImageKind::Gif, "image/gif"),
            (b"RIFF\0\0\0\0WEBPVP8 ", ImageKind::WebP, "image/webp"),
        ];
        for (bytes, kind, media_type) in fixtures {
            require(ImageKind::detect(bytes) == Some(*kind), format!("detect {media_type}"))?;
            require(kind.media_type() == *media_type, format!("media type {media_type}"))?;
            require(matches!(read_segments("mislabeled.txt", bytes).as_slice(), [DisplaySegment::Image(_)]), "image segment")?;
        }
        require(base64(b"foobar") == "Zm9vYmFy" && base64(b"f") == "Zg==", "base64 vectors")?;
        fs.write(&at("segments/readme.txt")?, b"hello").map_err(error)?;
        require(matches!(render_file(fs.as_ref(), &at("segments/readme.txt")?).map_err(error)?.as_slice(), [DisplaySegment::Text(text)] if text == "hello"), "render_file")?;
        Ok("text/diff/four image formats/base64/render_file".to_owned())
    });

    #[cfg(feature = "js")]
    report.check("javascript_contract", || {
        let output = sandbox_embedded::js::execute(
            Arc::clone(&fs),
            SANDBOX_ROOT,
            "fs.write('js/a.txt', 'from js'); shell.exec('cat js/a.txt'); fs.ls('js').join(',')",
            sandbox_embedded::js::RuntimeLimits::default(),
        )
        .map_err(error)?;
        require(
            output.value == "a.txt" && output.transcript == "from js",
            format!("{output:?}"),
        )?;
        let limited = sandbox_embedded::js::execute(
            Arc::clone(&fs),
            SANDBOX_ROOT,
            "while (true) {}",
            sandbox_embedded::js::RuntimeLimits {
                max_loop_iterations: 1_000,
                max_recursion_depth: 20,
                ..sandbox_embedded::js::RuntimeLimits::default()
            },
        );
        require(limited.is_err(), "infinite JavaScript loop was not stopped")?;
        require(
            sandbox_embedded::js::execute(
                Arc::clone(&fs),
                SANDBOX_ROOT,
                "fs.read('../../../etc/passwd')",
                sandbox_embedded::js::RuntimeLimits::default(),
            )
            .is_err(),
            "JavaScript path escape",
        )?;
        Ok(format!(
            "fs/shell globals, transcription, loop limit, and path isolation; value={}",
            output.value
        ))
    });

    #[cfg(feature = "vcs")]
    report.check("vcs_contract", || vcs_contract(fs.as_ref()));

    report
}

fn path_contract() -> Result<String, String> {
    let path = resolve("/workspace/a/b", "../note.txt").map_err(error)?;
    require(path.as_relative() == "a/note.txt", path.as_relative())?;
    require(
        path.as_virtual() == "/workspace/a/note.txt",
        path.as_virtual(),
    )?;
    require(
        path.file_name() == "note.txt" && path.to_string() == path.as_virtual(),
        "path display/file_name",
    )?;
    require(
        resolve(SANDBOX_ROOT, ".").map_err(error)?.as_relative() == ".",
        "root relative",
    )?;
    require(
        resolve("/workspace/a", "/etc/passwd")
            .map_err(error)?
            .as_virtual()
            == "/workspace/etc/passwd",
        "absolute path remapping",
    )?;
    require(
        resolve(SANDBOX_ROOT, " ").map_err(error)?.as_relative() == " ",
        "whitespace filename was not preserved",
    )?;
    for invalid in [
        "../escape",
        "a/../../escape",
        r"C:\\windows",
        "bad\\path",
        "bad\0path",
    ] {
        require(
            resolve(SANDBOX_ROOT, invalid).is_err(),
            format!("accepted invalid path {invalid:?}"),
        )?;
    }
    Ok("relative/absolute/root normalization, traversal/Windows/NUL rejection, and space preservation".to_owned())
}

fn filesystem_contract(fs: &dyn SandboxFs) -> Result<String, String> {
    let root = at("fs-lab")?;
    if fs.exists(&root) {
        fs.remove_dir_all(&root).map_err(error)?;
    }
    fs.create_dir_all(&at("fs-lab/nested")?).map_err(error)?;
    require(
        fs.exists(&root) && fs.is_dir(&root),
        "create_dir_all/exists/is_dir",
    )?;
    fs.write(&at("fs-lab/nested/b.txt")?, b"bb")
        .map_err(error)?;
    fs.write(&at("fs-lab/a.txt")?, b"a").map_err(error)?;
    require(
        fs.read(&at("fs-lab/a.txt")?).map_err(error)? == b"a",
        "read/write",
    )?;
    fs.create_new(&at("fs-lab/exclusive.txt")?, b"first")
        .map_err(error)?;
    require(
        fs.create_new(&at("fs-lab/exclusive.txt")?, b"second")
            .is_err(),
        "create_new overwrote an existing file",
    )?;
    require(
        fs.read(&at("fs-lab/exclusive.txt")?).map_err(error)? == b"first",
        "exclusive contents changed",
    )?;
    let entries = fs.list(&root).map_err(error)?;
    require(
        entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>()
            == ["a.txt", "exclusive.txt", "nested"],
        format!("{entries:?}"),
    )?;
    require(
        entries[0].size == 1 && !entries[0].is_dir && entries[2].is_dir && entries[2].size == 0,
        "directory entry metadata",
    )?;
    fs.copy(&at("fs-lab/a.txt")?, &at("fs-lab/copied/deep.txt")?)
        .map_err(error)?;
    fs.rename(&at("fs-lab/copied/deep.txt")?, &at("fs-lab/moved.txt")?)
        .map_err(error)?;
    require(
        fs.read(&at("fs-lab/moved.txt")?).map_err(error)? == b"a",
        "copy/rename",
    )?;
    fs.remove(&at("fs-lab/moved.txt")?).map_err(error)?;
    require(!fs.exists(&at("fs-lab/moved.txt")?), "remove")?;
    fs.remove_dir_all(&at("fs-lab/copied")?).map_err(error)?;
    require(!fs.exists(&at("fs-lab/copied")?), "remove_dir_all")?;

    #[cfg(not(target_family = "wasm"))]
    {
        let host = tempfile::tempdir().map_err(error)?;
        let shared: Arc<dyn SandboxFs> = sandbox_embedded::fs::CapFs::open_in(host.path())
            .map(Arc::new)
            .map_err(error)?;
        let probe = at("open-in.txt")?;
        shared.write(&probe, b"host-data").map_err(error)?;
        require(
            host.path()
                .join(sandbox_embedded::fs::CapFs::WORKSPACE_DIR)
                .join("open-in.txt")
                .exists(),
            "CapFs::open_in location",
        )?;
    }
    Ok(
        "all 11 SandboxFs operations, path types, sorted entries, and target constructor"
            .to_owned(),
    )
}

fn shell_command_surface(fs: &dyn SandboxFs) -> Result<String, String> {
    fs.create_dir_all(&at("commands")?).map_err(error)?;
    fs.write(&at("commands/data.txt")?, b"beta\napple\napple\n")
        .map_err(error)?;
    fs.write(&at("commands/fields.csv")?, b"a,b\nc,d\n")
        .map_err(error)?;
    fs.write(&at("commands/other.txt")?, b"beta\nAPPLE\n")
        .map_err(error)?;
    fs.write(&at("commands/data.json")?, br#"{"a":1}"#)
        .map_err(error)?;
    let mut shell = Shell::with_cwd(fs, "/workspace/commands");
    let commands = [
        "basename /workspace/commands/data.txt .txt",
        "cat data.txt",
        "cp data.txt copied.txt",
        "cut -d , -f 1 fields.csv",
        "diff data.txt other.txt",
        "dirname /workspace/commands/data.txt",
        "echo hello",
        "find . data",
        "grep apple data.txt",
        "head -n 1 data.txt",
        "ls",
        "mkdir made/nested",
        "mktemp tempXXXX",
        "mv copied.txt moved.txt",
        "printf '%s\\n' value",
        "pwd",
        "rm moved.txt",
        "sed s/apple/orange/ data.txt",
        "sort data.txt",
        "tail -n 1 data.txt",
        "touch touched.txt",
        "wc data.txt",
        "echo 'abc' | tr a-z A-Z",
        "printf 'a\\na\\n' | uniq",
        "printf 'a b\\n' | awk '{print $1}'",
        "printf 'tee-data' | tee tee.txt",
        "cd made",
        "cd /workspace/commands",
    ];
    for line in commands {
        let output = shell.run(line);
        require(output.success(), format!("{line}: {}", output.stderr))?;
    }
    #[cfg(feature = "jq")]
    {
        let output = shell.run("cat data.json | jq .a");
        require(
            output.success() && output.stdout.trim() == "1",
            format!("jq: {}", output.stderr),
        )?;
    }
    #[cfg(not(feature = "jq"))]
    require(
        !shell.run("cat data.json | jq .a").success(),
        "jq unexpectedly available without its feature",
    )?;
    let supported = Shell::supported();
    let expected = 27 + usize::from(cfg!(feature = "jq")) + 2 * usize::from(cfg!(feature = "vcs"));
    require(supported.len() == expected, format!("{supported:?}"))?;
    Ok(format!(
        "executed every base command plus feature-appropriate jq; advertised={expected}"
    ))
}

async fn backend_contract(fs: Arc<dyn SandboxFs>) -> Result<String, String> {
    let backend = EmbeddedBackend::new(Arc::clone(&fs));
    require(Arc::ptr_eq(backend.fs(), &fs), "backend fs accessor")?;
    require(
        !backend.supports_spawn()
            && !backend.publishes_on_push()
            && !backend.requires_host_directory()
            && !backend.requires_ripgrep(),
        "capability predicates",
    )?;
    let state = repo_state("backend-thread");
    let sandbox = backend.create_sandbox(&state).await.map_err(error)?;
    require(
        sandbox == Path::new("/workspace/backend-thread"),
        "create_sandbox path",
    )?;
    backend
        .write_file(&sandbox, "backend.txt", b"needle\n")
        .await
        .map_err(error)?;
    require(
        backend
            .read_file(&sandbox, "backend.txt")
            .await
            .map_err(error)?
            == b"needle\n",
        "backend read/write",
    )?;
    require(
        backend.file_exists(&sandbox, "backend.txt").await,
        "file_exists",
    )?;
    require(
        backend
            .create_file(&sandbox, "backend.txt", b"overwrite")
            .await
            .is_err(),
        "create_file overwrite",
    )?;
    backend
        .create_file(&sandbox, "new.txt", b"new")
        .await
        .map_err(error)?;
    require(
        backend
            .grep(&sandbox, "needle", ".", None)
            .await
            .map_err(error)?
            .contains("backend.txt:1"),
        "grep",
    )?;
    require(
        backend
            .diff_files(&sandbox, &state)
            .await
            .map_err(error)?
            .len()
            == 2,
        "diff_files",
    )?;
    require(
        backend
            .push_sandbox(&sandbox, &state.group_id, None)
            .await
            .is_err(),
        "push falsely succeeded",
    )?;
    require(
        backend
            .describe_sandbox(&sandbox, &state, "description")
            .await
            .is_ok(),
        "describe default",
    )?;
    require(
        backend
            .detect_external_change(&sandbox, &state)
            .await
            .is_none(),
        "external change default",
    )?;
    require(
        backend
            .squash_sandbox(&sandbox, &state, "other")
            .await
            .is_err(),
        "squash unexpectedly succeeded",
    )?;
    let group = ThreadId::from("detect".to_owned());
    let context = CloneContext {
        group_id: &group,
        requested_path: "/workspace",
        bookmark: "b",
        base_bookmark: None,
    };
    require(
        backend
            .detect_mode(&context)
            .await
            .map_err(error)?
            .is_none(),
        "detect_mode",
    )?;
    require(
        backend.init_direct("backend-direct").await.map_err(error)? == "/workspace/backend-direct",
        "init_direct",
    )?;
    backend.cleanup_sandbox(&sandbox).await.map_err(error)?;
    require(
        backend
            .read_file(&sandbox, "backend.txt")
            .await
            .map_err(error)?
            == b"needle\n",
        "ordinary cleanup discarded the cached workspace",
    )?;
    backend
        .cleanup_sandbox_permanently(&ThreadId::from("backend-thread".to_owned()))
        .await
        .map_err(error)?;
    require(
        !fs.exists(&at("backend-thread")?),
        "permanent cleanup left the sandbox behind",
    )?;
    let permanent = backend
        .create_sandbox(&repo_state("backend-permanent"))
        .await
        .map_err(error)?;
    let permanent_path = Path::new(&permanent);
    backend
        .cleanup_sandbox_permanently(&ThreadId::from("backend-permanent".to_owned()))
        .await
        .map_err(error)?;
    require(
        !permanent_path.exists() && !fs.exists(&at("backend-permanent")?),
        "second permanent cleanup",
    )?;
    Ok("capabilities, scoped file tools, cached lifecycle, diff/search, direct mode, and explicit push/squash refusal".to_owned())
}

#[cfg(target_family = "wasm")]
async fn wasm_opfs_contract(fs: Arc<dyn SandboxFs>) -> Result<String, String> {
    sandbox_embedded::opfs::clear().await.map_err(error)?;
    require(
        sandbox_embedded::opfs::read()
            .await
            .map_err(error)?
            .is_none(),
        "cleared OPFS state was not empty",
    )?;
    let snapshot = Snapshot::capture(fs.as_ref()).map_err(error)?;
    let limits = sandbox_embedded::snapshot::SnapshotLimits {
        chunk_bytes: 4096,
        ..sandbox_embedded::snapshot::SnapshotLimits::default()
    };
    sandbox_embedded::opfs::write_fs(fs.as_ref(), limits)
        .await
        .map_err(error)?;
    let persisted = sandbox_embedded::opfs::read_with_limits(limits)
        .await
        .map_err(error)?
        .ok_or_else(|| "OPFS snapshot missing immediately after write".to_owned())?;
    require(
        persisted == snapshot,
        format!("OPFS snapshot differs after read: persisted={persisted:?} expected={snapshot:?}"),
    )?;
    let mut restored = sandbox_embedded::fs::MemoryFs::new();
    restored.restore(&persisted).map_err(error)?;
    let bytes = restored.read(&at("persist/restart.txt")?).map_err(error)?;
    require(
        bytes == b"survived restart",
        "restored OPFS payload differs",
    )?;
    sandbox_embedded::opfs::clear().await.map_err(error)?;
    let incremental = sandbox_embedded::fs::MemoryFs::new();
    incremental
        .write(&at("incremental/a.txt")?, b"first")
        .map_err(error)?;
    incremental
        .write(&at("incremental/b.txt")?, b"remove me")
        .map_err(error)?;
    incremental
        .write(&at("incremental/unchanged.txt")?, b"reuse me")
        .map_err(error)?;
    incremental
        .create_dir_all(&at("incremental/empty")?)
        .map_err(error)?;
    let first = sandbox_embedded::opfs::write_incremental(&incremental, limits)
        .await
        .map_err(error)?;
    require(
        first.generation == 1 && first.written_files == 3 && first.reused_files == 0,
        format!("first incremental commit: {first:?}"),
    )?;
    let expected_first = Snapshot::capture(&incremental).map_err(error)?;
    require(
        sandbox_embedded::opfs::read_with_limits(limits)
            .await
            .map_err(error)?
            == Some(expected_first.clone()),
        "first incremental snapshot differs",
    )?;
    let health = sandbox_embedded::opfs::storage_health()
        .await
        .map_err(error)?;
    require(
        health.quota > 0 && health.usage > 0,
        format!("storage health was not populated: {health:?}"),
    )?;

    incremental
        .write(&at("incremental/a.txt")?, b"changed")
        .map_err(error)?;
    incremental
        .remove(&at("incremental/b.txt")?)
        .map_err(error)?;
    incremental
        .write(&at("incremental/c.txt")?, b"new")
        .map_err(error)?;
    let second = sandbox_embedded::opfs::write_incremental(&incremental, limits)
        .await
        .map_err(error)?;
    require(
        second.generation == 2
            && second.written_files == 2
            && second.reused_files == 1
            && second.deleted_files == 1,
        format!("second incremental commit: {second:?}"),
    )?;
    let expected_second = Snapshot::capture(&incremental).map_err(error)?;
    require(
        sandbox_embedded::opfs::read_with_limits(limits)
            .await
            .map_err(error)?
            == Some(expected_second),
        "second incremental snapshot differs",
    )?;
    require(
        incremental.dirty_state().map_err(error)?.files.is_empty(),
        "successful incremental commit left dirty files",
    )?;
    corrupt_default_manifest().await?;
    let recovered = sandbox_embedded::opfs::read_with_limits(limits)
        .await
        .map_err(error)?
        .ok_or_else(|| "corrupt manifest lost the previous generation".to_owned())?;
    require(
        recovered == expected_first,
        "corrupt manifest did not fall back to the previous generation",
    )?;
    sandbox_embedded::opfs::clear().await.map_err(error)?;
    require(
        sandbox_embedded::opfs::read_with_limits(limits)
            .await
            .map_err(error)?
            .is_none(),
        "clear left an incremental snapshot behind",
    )?;

    let alpha = sandbox_embedded::fs::MemoryFs::new();
    alpha.write(&at("alpha.txt")?, b"alpha").map_err(error)?;
    let beta = sandbox_embedded::fs::MemoryFs::new();
    beta.write(&at("beta.txt")?, b"beta").map_err(error)?;
    sandbox_embedded::opfs::write_incremental_workspace("alpha", &alpha, limits)
        .await
        .map_err(error)?;
    sandbox_embedded::opfs::write_incremental_workspace("beta", &beta, limits)
        .await
        .map_err(error)?;
    let alpha_snapshot = sandbox_embedded::opfs::read_workspace_with_limits("alpha", limits)
        .await
        .map_err(error)?
        .ok_or_else(|| "alpha workspace missing".to_owned())?;
    let beta_snapshot = sandbox_embedded::opfs::read_workspace_with_limits("beta", limits)
        .await
        .map_err(error)?
        .ok_or_else(|| "beta workspace missing".to_owned())?;
    require(
        alpha_snapshot
            .files
            .iter()
            .all(|file| file.path == "alpha.txt")
            && beta_snapshot
                .files
                .iter()
                .all(|file| file.path == "beta.txt"),
        "OPFS workspaces were not isolated",
    )?;
    sandbox_embedded::opfs::with_workspace_lock("alpha", async {
        sandbox_embedded::opfs::read_workspace_with_limits("alpha", limits).await
    })
    .await
    .map_err(error)?;
    require(
        sandbox_embedded::opfs::read_workspace_with_limits("../escape", limits)
            .await
            .is_err(),
        "invalid workspace id was accepted",
    )?;
    sandbox_embedded::opfs::clear_workspace("alpha")
        .await
        .map_err(error)?;
    require(
        sandbox_embedded::opfs::read_workspace_with_limits("alpha", limits)
            .await
            .map_err(error)?
            .is_none()
            && sandbox_embedded::opfs::read_workspace_with_limits("beta", limits)
                .await
                .map_err(error)?
                .is_some(),
        "workspace clear was not isolated",
    )?;
    sandbox_embedded::opfs::clear_workspace("beta")
        .await
        .map_err(error)?;

    sandbox_embedded::opfs::write_fs(fs.as_ref(), limits)
        .await
        .map_err(error)?;

    Ok(format!(
        "streamed and incremental persistence passed in the worker; {} legacy files and generations {}→{}",
        persisted.len(),
        first.generation,
        second.generation
    ))
}

#[cfg(target_family = "wasm")]
async fn corrupt_default_manifest() -> Result<(), String> {
    let source = r#"(async () => {
        const root = await navigator.storage.getDirectory();
        const v2 = await root.getDirectoryHandle("sandbox-v2");
        const manifest = await v2.getFileHandle("manifest-v1.json");
        const writable = await manifest.createWritable({ mode: "exclusive" });
        await writable.write("{");
        await writable.close();
    })()"#;
    let promise = js_sys::eval(source).map_err(|error| format!("{error:?}"))?;
    wasm_bindgen_futures::JsFuture::from(js_sys::Promise::from(promise))
        .await
        .map(|_| ())
        .map_err(|error| format!("corrupt manifest fixture: {error:?}"))
}

async fn metadata_contract(fs: Arc<dyn SandboxFs>) -> Result<String, String> {
    let store = EmbeddedMetadataStore::new(fs);
    require(
        store
            .get(&ThreadId::from("missing".to_owned()))
            .await
            .map_err(error)?
            .is_none(),
        "missing metadata",
    )?;
    for id in ["metadata-a", "metadata-b"] {
        store.put(&repo_state(id)).await.map_err(error)?;
    }
    require(
        store
            .get(&ThreadId::from("metadata-a".to_owned()))
            .await
            .map_err(error)?
            .is_some_and(|state| state.bookmark == "sandbox-metadata-a"),
        "metadata get/put",
    )?;
    require(
        store.list_all().await.map_err(error)?.len() == 2,
        "metadata list_all",
    )?;
    store
        .delete(&ThreadId::from("metadata-a".to_owned()))
        .await
        .map_err(error)?;
    store
        .delete(&ThreadId::from("metadata-a".to_owned()))
        .await
        .map_err(error)?;
    require(
        store
            .get(&ThreadId::from("metadata-a".to_owned()))
            .await
            .map_err(error)?
            .is_none(),
        "metadata delete",
    )?;
    Ok("put/get/list/delete, missing entries, and idempotent deletion".to_owned())
}

fn repo_state(id: &str) -> RepoState {
    RepoState {
        group_id: ThreadId::from(id.to_owned()),
        remote_uri: SANDBOX_ROOT.to_owned(),
        bookmark: format!("sandbox-{id}"),
        mode: SandboxMode::Direct,
        sandbox_path: None,
        write_orig_granted: true,
        write_path_grants: Default::default(),
        root_thread_id: None,
    }
}

#[cfg(feature = "vcs")]
fn vcs_contract(fs: &dyn SandboxFs) -> Result<String, String> {
    use sandbox_embedded::vcs::commands::{JjStore, git, jj};
    use sandbox_embedded::vcs::objects::{DEFAULT_REF, ObjectStore, TreeEntry};
    use sandbox_embedded::vcs::{Signature, write_commit, write_tree_for};

    let root = at("vcs")?;
    fs.create_dir_all(&root).map_err(error)?;
    fs.write(&at("vcs/hello.txt")?, b"hello\n").map_err(error)?;
    let store = ObjectStore::init(fs, &root).map_err(error)?;
    require(store.is_initialised(), "ObjectStore initialization")?;
    let blob = store.write_blob(b"hello\n").map_err(error)?;
    require(
        blob == "ce013625030ba8dba906f756967f9e9ca394464a",
        "published blob id",
    )?;
    require(
        store.read_object(blob).map_err(error)? == b"hello\n",
        "blob round trip",
    )?;
    let another_tree = store
        .write_tree(vec![TreeEntry {
            mode: gix_object::tree::EntryKind::Blob.into(),
            name: "hello.txt".to_owned(),
            id: blob,
        }])
        .map_err(error)?;
    require(
        !store.read_object(another_tree).map_err(error)?.is_empty(),
        "tree object round trip",
    )?;
    let tree = write_tree_for(&store, fs, &root, true).map_err(error)?;
    let commit =
        write_commit(&store, tree, Vec::new(), "initial", &Signature::default()).map_err(error)?;
    store.set_ref(DEFAULT_REF, commit).map_err(error)?;
    require(
        store.get_ref(DEFAULT_REF).map_err(error)? == Some(commit),
        "get_ref",
    )?;
    require(
        store.head_ref().map_err(error)?.as_deref() == Some(DEFAULT_REF),
        "head_ref",
    )?;
    require(
        store.head_commit().map_err(error)? == Some(commit),
        "head_commit",
    )?;
    require(
        ObjectStore::open(fs, &root)
            .map_err(error)?
            .is_initialised(),
        "ObjectStore::open",
    )?;

    for arguments in [
        vec!["status"],
        vec!["add", "hello.txt"],
        vec!["commit", "-m", "second"],
        vec!["log"],
        vec!["diff"],
    ] {
        let arguments: Vec<String> = arguments.into_iter().map(str::to_owned).collect();
        let output = git(fs, &root.as_virtual(), &arguments);
        require(
            output.success(),
            format!("git {arguments:?}: {}", output.stderr),
        )?;
    }
    require(
        !git(fs, &root.as_virtual(), &["checkout".to_owned()]).success(),
        "git checkout should be an explicit refusal",
    )?;

    let jj_root = at("jj")?;
    fs.create_dir_all(&jj_root).map_err(error)?;
    for arguments in [
        vec!["init"],
        vec!["describe", "-m", "work"],
        vec!["st"],
        vec!["diff"],
        vec!["log"],
        vec!["new"],
        vec!["bookmark", "create", "main"],
        vec!["bookmark", "list"],
        vec!["undo"],
    ] {
        let arguments: Vec<String> = arguments.into_iter().map(str::to_owned).collect();
        let output = jj(fs, &jj_root.as_virtual(), &arguments);
        require(
            output.success(),
            format!("jj {arguments:?}: {}", output.stderr),
        )?;
    }
    let jj_store = JjStore::open(fs, &jj_root).map_err(error)?;
    let state = jj_store.load().map_err(error)?;
    jj_store.save(&state).map_err(error)?;
    require(!state.wc_change_id.0.is_empty(), "jj change id")?;
    let mut shell = Shell::with_cwd(fs, root.as_virtual());
    require(shell.run("git status").success(), "git shell routing")?;
    let mut shell = Shell::with_cwd(fs, jj_root.as_virtual());
    require(shell.run("jj st").success(), "jj shell routing")?;
    Ok(
        "real blob/tree/commit objects, refs, git and jj public commands/stores, and shell routing"
            .to_owned(),
    )
}

fn at(path: &str) -> Result<sandbox_embedded::SandboxPath, String> {
    resolve(SANDBOX_ROOT, path).map_err(error)
}

fn error(error: impl std::fmt::Display) -> String {
    error.to_string()
}
