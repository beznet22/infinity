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
