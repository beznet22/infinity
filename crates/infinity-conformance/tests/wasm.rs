#![cfg(target_family = "wasm")]

use wasm_bindgen_test::wasm_bindgen_test;

wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

#[wasm_bindgen_test]
async fn browser_host_conformance() {
    let report = infinity_conformance::run_wasm().await;
    assert!(report.passed(), "{}", report.to_json());
}
