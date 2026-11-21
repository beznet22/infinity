mod report;
mod scenarios;

#[cfg(not(target_family = "wasm"))]
use report::Report;
use std::sync::Arc;

#[cfg(not(target_family = "wasm"))]
#[tokio::main]
async fn main() {
    let options = native_options();
    let (workspace, _temporary) = match options.workspace {
        Some(path) => (path, None),
        None => {
            let temporary = tempfile::tempdir().expect("create harness tempdir");
            (temporary.path().to_path_buf(), Some(temporary))
        }
    };
    let fs: Arc<dyn sandbox_embedded::SandboxFs> = Arc::new(
        sandbox_embedded::fs::CapFs::open(&workspace).expect("open native scenario workspace"),
    );
    let report = scenarios::run(fs, &options.phase).await;
    emit(&report);
    let failures = report.failures();
    if let Err(error) = report.ensure_complete(scenarios::expected_for_phase(&options.phase)) {
        eprintln!("{error}");
        std::process::exit(2);
    }
    if failures > 0 {
        eprintln!("{failures} API scenario(s) failed");
        std::process::exit(1);
    }
}

#[cfg(not(target_family = "wasm"))]
struct NativeOptions {
    workspace: Option<std::path::PathBuf>,
    phase: String,
}

#[cfg(not(target_family = "wasm"))]
fn native_options() -> NativeOptions {
    let mut workspace = None;
    let mut phase = "full".to_owned();
    let mut args = std::env::args().skip(1);
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--workspace" => {
                workspace = Some(std::path::PathBuf::from(
                    args.next().expect("--workspace requires a path"),
                ));
            }
            "--phase" => {
                phase = args
                    .next()
                    .expect("--phase requires prepare, verify, or full");
            }
            other => panic!("unknown argument: {other}"),
        }
    }
    assert!(
        matches!(phase.as_str(), "prepare" | "verify" | "full"),
        "unknown phase: {phase}"
    );
    NativeOptions { workspace, phase }
}

#[cfg(not(target_family = "wasm"))]
fn emit(report: &Report) {
    println!("SANDBOX_API_REPORT_BEGIN");
    println!(
        "{}",
        serde_json::to_string(report).expect("serialize scenario report")
    );
    println!("SANDBOX_API_REPORT_END");
}

#[cfg(target_family = "wasm")]
fn main() {}

#[cfg(target_family = "wasm")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub async fn run_api_scenarios(phase: String) -> Result<String, wasm_bindgen::JsValue> {
    if phase == "core" {
        let memory = sandbox_embedded::fs::MemoryFs::new();
        let fs: Arc<dyn sandbox_embedded::SandboxFs> = Arc::new(memory);
        let report = scenarios::run_core(fs, &phase).await;
        report
            .ensure_complete(scenarios::expected_core_for_phase(&phase))
            .map_err(|error| wasm_bindgen::JsValue::from_str(&error))?;
        return serde_json::to_string(&report)
            .map_err(|error| wasm_bindgen::JsValue::from_str(&error.to_string()));
    }
    if phase == "quota" {
        let mut report = report::Report::new(phase);
        report
            .check_async("quota_failure_preserves_previous_generation", async {
                use sandbox_embedded::fs::{MemoryFs, SANDBOX_ROOT, SandboxFs, resolve};
                use sandbox_embedded::snapshot::SnapshotLimits;

                sandbox_embedded::opfs::clear()
                    .await
                    .map_err(|error| error.to_string())?;
                let memory = MemoryFs::new();
                let baseline = resolve(SANDBOX_ROOT, "quota/baseline.txt")
                    .map_err(|error| error.to_string())?;
                memory
                    .write(&baseline, b"survives quota failure")
                    .map_err(|error| error.to_string())?;
                sandbox_embedded::opfs::write_incremental_workspace(
                    "quota-probe",
                    &memory,
                    SnapshotLimits::default(),
                )
                .await
                .map_err(|error| error.to_string())?;
                let before = sandbox_embedded::opfs::read_workspace_with_limits(
                    "quota-probe",
                    SnapshotLimits::default(),
                )
                .await
                .map_err(|error| error.to_string())?
                .ok_or_else(|| "baseline generation missing".to_owned())?;

                let health = sandbox_embedded::opfs::storage_health()
                    .await
                    .map_err(|error| error.to_string())?;
                crate::report::require(health.quota > 0, "storage quota is zero")?;
                crate::report::require(health.usage > 0, "storage usage is zero")?;

                let oversized = resolve(SANDBOX_ROOT, "quota/oversized.bin")
                    .map_err(|error| error.to_string())?;
                memory
                    .write(&oversized, &vec![0x5a; 4 * 1024 * 1024])
                    .map_err(|error| error.to_string())?;
                let error = sandbox_embedded::opfs::write_incremental_workspace(
                    "quota-probe",
                    &memory,
                    SnapshotLimits::default(),
                )
                .await
                .expect_err("oversized commit unexpectedly fit the quota");
                crate::report::require(
                    matches!(error, sandbox_core::error::SandboxError::StorageQuota(_)),
                    format!("quota failure was not typed: {error}"),
                )?;

                let after = sandbox_embedded::opfs::read_workspace_with_limits(
                    "quota-probe",
                    SnapshotLimits::default(),
                )
                .await
                .map_err(|error| error.to_string())?
                .ok_or_else(|| "previous generation disappeared after quota failure".to_owned())?;
                crate::report::require(
                    after == before,
                    "quota failure changed the readable snapshot",
                )?;
                sandbox_embedded::opfs::clear_workspace("quota-probe")
                    .await
                    .map_err(|error| error.to_string())?;
                Ok(format!(
                    "oversized commit failed as StorageQuota; generation preserved with quota={} usage={}",
                    health.quota, health.usage
                ))
            })
            .await;
        return serde_json::to_string(&report)
            .map_err(|error| wasm_bindgen::JsValue::from_str(&error.to_string()));
    }
    if phase == "opfs" {
        let mut report = report::Report::new(phase);
        report
            .check_async("opfs_transport_smoke", async {
                sandbox_embedded::opfs::clear()
                    .await
                    .map_err(|error| error.to_string())?;
                let initial = sandbox_embedded::opfs::read()
                    .await
                    .map_err(|error| error.to_string())?;
                crate::report::require(initial.is_none(), "initial OPFS state is not empty")?;
                let snapshot = sandbox_embedded::Snapshot::default();
                sandbox_embedded::opfs::write(&snapshot)
                    .await
                    .map_err(|error| error.to_string())?;
                let persisted = sandbox_embedded::opfs::read()
                    .await
                    .map_err(|error| error.to_string())?;
                crate::report::require(persisted == Some(snapshot), "OPFS transport round trip")?;
                sandbox_embedded::opfs::clear()
                    .await
                    .map_err(|error| error.to_string())?;
                Ok("direct OPFS transport round trip in a dedicated worker".to_owned())
            })
            .await;
        report
            .check_async("opfs_error_classification", async {
                set_snapshot_collision(true).await?;
                let read = sandbox_embedded::opfs::read().await;
                let clear = sandbox_embedded::opfs::clear().await;
                set_snapshot_collision(false).await?;
                crate::report::require(
                    read.is_err(),
                    "a snapshot path of the wrong type was reported as absence",
                )?;
                crate::report::require(
                    clear.is_err(),
                    "clear ignored a non-NotFound removal failure",
                )?;
                Ok("non-NotFound OPFS read and clear failures propagate".to_owned())
            })
            .await;
        return serde_json::to_string(&report)
            .map_err(|error| wasm_bindgen::JsValue::from_str(&error.to_string()));
    }
    if !matches!(phase.as_str(), "prepare" | "verify" | "full") {
        return Err(wasm_bindgen::JsValue::from_str("unknown scenario phase"));
    }
    report::scenario_started("wasm_entry");
    let mut memory = sandbox_embedded::fs::MemoryFs::new();
    report::scenario_started("memory_fs_created");
    if phase == "verify" {
        let snapshot = sandbox_embedded::opfs::read()
            .await
            .map_err(|error| wasm_bindgen::JsValue::from_str(&error.to_string()))?
            .ok_or_else(|| wasm_bindgen::JsValue::from_str("OPFS snapshot missing on reload"))?;
        memory
            .restore(&snapshot)
            .map_err(|error| wasm_bindgen::JsValue::from_str(&error.to_string()))?;
    }
    let fs: Arc<dyn sandbox_embedded::SandboxFs> = Arc::new(memory);
    report::scenario_started("shared_run_start");
    let report = scenarios::run(fs, &phase).await;
    report
        .ensure_complete(scenarios::expected_for_phase(&phase))
        .map_err(|error| wasm_bindgen::JsValue::from_str(&error))?;
    serde_json::to_string(&report)
        .map_err(|error| wasm_bindgen::JsValue::from_str(&error.to_string()))
}

/// Hold one workspace's Web Lock for a bounded period.
#[cfg(target_family = "wasm")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub async fn hold_workspace_lock(
    workspace: String,
    milliseconds: u32,
) -> Result<(), wasm_bindgen::JsValue> {
    sandbox_embedded::opfs::with_workspace_lock(&workspace, async move {
        sleep_milliseconds(milliseconds)
            .await
            .map_err(sandbox_core::error::SandboxError::Other)
    })
    .await
    .map_err(|error| wasm_bindgen::JsValue::from_str(&error.to_string()))
}

/// Acquire and immediately release one workspace's Web Lock.
#[cfg(target_family = "wasm")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub async fn probe_workspace_lock(workspace: String) -> Result<(), wasm_bindgen::JsValue> {
    sandbox_embedded::opfs::with_workspace_lock(&workspace, async { Ok(()) })
        .await
        .map_err(|error| wasm_bindgen::JsValue::from_str(&error.to_string()))
}

#[cfg(target_family = "wasm")]
async fn sleep_milliseconds(milliseconds: u32) -> Result<(), String> {
    use wasm_bindgen::JsCast;

    let promise = js_sys::Promise::new(&mut |resolve, reject| {
        let global = js_sys::global();
        let set_timeout =
            js_sys::Reflect::get(&global, &wasm_bindgen::JsValue::from_str("setTimeout"))
                .ok()
                .and_then(|value| value.dyn_into::<js_sys::Function>().ok());
        let Some(set_timeout) = set_timeout else {
            let _ = reject.call1(
                &wasm_bindgen::JsValue::UNDEFINED,
                &wasm_bindgen::JsValue::from_str("setTimeout is unavailable"),
            );
            return;
        };
        let callback = wasm_bindgen::closure::Closure::once_into_js(move || {
            let _ = resolve.call0(&wasm_bindgen::JsValue::UNDEFINED);
        });
        if let Err(error) = set_timeout.call2(
            &global,
            &callback,
            &wasm_bindgen::JsValue::from_f64(milliseconds as f64),
        ) {
            let _ = reject.call1(&wasm_bindgen::JsValue::UNDEFINED, &error);
        }
    });
    wasm_bindgen_futures::JsFuture::from(promise)
        .await
        .map(|_| ())
        .map_err(|error| format!("setTimeout failed: {error:?}"))
}

#[cfg(target_family = "wasm")]
async fn set_snapshot_collision(create: bool) -> Result<(), String> {
    let source = format!(
        r#"(async () => {{
            const root = await navigator.storage.getDirectory();
            await root.removeEntry("sandbox-v1.snap", {{ recursive: true }}).catch((error) => {{
                if (error.name !== "NotFoundError") throw error;
            }});
            if ({create}) {{
                const collision = await root.getDirectoryHandle("sandbox-v1.snap", {{ create: true }});
                await collision.getFileHandle("child", {{ create: true }});
            }}
        }})()"#
    );
    let promise = js_sys::eval(&source).map_err(|error| format!("{error:?}"))?;
    wasm_bindgen_futures::JsFuture::from(js_sys::Promise::from(promise))
        .await
        .map(|_| ())
        .map_err(|error| format!("{error:?}"))
}
