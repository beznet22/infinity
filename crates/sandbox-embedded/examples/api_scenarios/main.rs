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
