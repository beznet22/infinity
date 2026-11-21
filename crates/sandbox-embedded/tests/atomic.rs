#![cfg(not(target_family = "wasm"))]

use sandbox_embedded::SandboxFs;

#[test]
fn native_writes_are_atomic_under_a_disk_limit() {
    let dir = tempfile::tempdir().expect("bug: atomic write fixture");
    let original = vec![b'o'; 128 * 1024];
    std::fs::write(dir.path().join("target.bin"), &original).expect("bug: write original");

    let executable = std::env::current_exe().expect("bug: current test executable");
    let command = format!(
        "trap '' XFSZ; ulimit -f 1; exec {} native_write_limit_child --exact --nocapture",
        shell_words::quote(
            executable
                .to_str()
                .expect("bug: test executable path is UTF-8")
        )
    );
    let status = std::process::Command::new("bash")
        .arg("-c")
        .arg(command)
        .env("SANDBOX_ATOMIC_CHILD_ROOT", dir.path())
        .status()
        .expect("bug: run atomic write child");
    assert!(
        status.success(),
        "the child failed outside its write assertion"
    );

    let after = std::fs::read(dir.path().join("target.bin")).expect("bug: reread target");
    assert_eq!(
        after, original,
        "a failed replacement must leave the previous file intact"
    );
}

#[test]
fn concurrent_appends_do_not_lose_payloads() {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Barrier};

    let dir = tempfile::tempdir().expect("bug: concurrent append fixture");
    let fs: Arc<dyn SandboxFs> =
        Arc::new(sandbox_embedded::fs::CapFs::open(dir.path()).expect("bug: open append sandbox"));
    let path = sandbox_embedded::resolve(sandbox_embedded::SANDBOX_ROOT, "append.log")
        .expect("bug: resolve append path");
    fs.write(&path, b"").expect("bug: initialize append file");

    let barrier = Arc::new(Barrier::new(8));
    let mut threads = Vec::new();
    for thread in 0..8 {
        let fs = Arc::clone(&fs);
        let path = path.clone();
        let barrier = Arc::clone(&barrier);
        threads.push(std::thread::spawn(move || {
            barrier.wait();
            for sequence in 0..100 {
                let line = format!("thread-{thread}-{sequence}\n");
                fs.append(&path, line.as_bytes())
                    .expect("bug: concurrent append");
            }
        }));
    }
    for thread in threads {
        thread.join().expect("bug: append thread panicked");
    }

    let contents = fs.read(&path).expect("bug: read append log");
    let text = String::from_utf8(contents).expect("bug: append log is UTF-8");
    let mut counts = BTreeMap::new();
    for line in text.lines() {
        let mut parts = line.split('-');
        let marker = parts.next().expect("bug: append line marker");
        assert_eq!(marker, "thread");
        let thread = parts
            .next()
            .expect("bug: append line thread")
            .parse::<usize>()
            .expect("bug: append thread number");
        *counts.entry(thread).or_insert(0usize) += 1;
    }
    assert_eq!(counts.len(), 8);
    assert!(counts.values().all(|count| *count == 100), "{counts:?}");
}

#[test]
fn concurrent_mktemp_calls_never_share_a_name() {
    use std::collections::BTreeSet;
    use std::sync::{Arc, Barrier};

    let dir = tempfile::tempdir().expect("bug: mktemp fixture");
    let fs: Arc<dyn SandboxFs> =
        Arc::new(sandbox_embedded::fs::CapFs::open(dir.path()).expect("bug: open mktemp sandbox"));
    let root = sandbox_embedded::resolve(sandbox_embedded::SANDBOX_ROOT, ".")
        .expect("bug: resolve mktemp root");
    let barrier = Arc::new(Barrier::new(8));
    let mut threads = Vec::new();
    for _ in 0..8 {
        let fs = Arc::clone(&fs);
        let root = root.clone();
        let barrier = Arc::clone(&barrier);
        threads.push(std::thread::spawn(move || {
            barrier.wait();
            let mut created = Vec::new();
            for _ in 0..25 {
                created.push(
                    sandbox_embedded::commands::files::mktemp(fs.as_ref(), &root, "race", false)
                        .expect("bug: mktemp failed"),
                );
            }
            created
        }));
    }
    let mut all = Vec::new();
    for thread in threads {
        all.extend(thread.join().expect("bug: mktemp thread panicked"));
    }
    let unique: BTreeSet<&String> = all.iter().collect();
    assert_eq!(all.len(), unique.len(), "mktemp returned duplicate names");
    assert!(
        all.iter().all(|path| {
            sandbox_embedded::resolve(sandbox_embedded::SANDBOX_ROOT, path)
                .is_ok_and(|path| fs.exists(&path))
        }),
        "a returned temporary path does not exist"
    );
}

#[test]
fn native_write_limit_child() {
    let Ok(root) = std::env::var("SANDBOX_ATOMIC_CHILD_ROOT") else {
        return;
    };
    let fs = sandbox_embedded::fs::CapFs::open(root).expect("bug: child opens sandbox");
    let path = sandbox_embedded::resolve(sandbox_embedded::SANDBOX_ROOT, "target.bin")
        .expect("bug: child resolves target");
    let oversized = vec![b'n'; 4 * 1024 * 1024];
    let result = fs.write(&path, &oversized);
    assert!(
        result.is_err(),
        "the file-size limit must make the staged write fail"
    );
}
