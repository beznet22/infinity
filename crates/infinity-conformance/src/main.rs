#[cfg(not(target_family = "wasm"))]
#[tokio::main(flavor = "current_thread")]
async fn main() {
    let report = infinity_conformance::run_native().await;
    println!("CONFORMANCE_REPORT_BEGIN");
    println!("{}", report.to_json());
    println!("CONFORMANCE_REPORT_END");
    if !report.passed() {
        std::process::exit(1);
    }
}

#[cfg(target_family = "wasm")]
fn main() {}
