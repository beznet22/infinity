use serde::Serialize;
use std::future::Future;

#[derive(Debug, Serialize)]
pub struct Report {
    pub platform: &'static str,
    pub phase: String,
    pub results: Vec<ScenarioResult>,
}

impl Report {
    pub fn new(phase: impl Into<String>) -> Self {
        Self {
            platform: if cfg!(target_family = "wasm") {
                "wasm"
            } else {
                "native"
            },
            phase: phase.into(),
            results: Vec::new(),
        }
    }

    pub fn push(&mut self, name: &'static str, outcome: Result<String, String>) {
        self.results.push(match outcome {
            Ok(details) => ScenarioResult::pass(name, details),
            Err(error) => ScenarioResult::fail(name, error),
        });
    }

    pub fn check(&mut self, name: &'static str, scenario: impl FnOnce() -> Result<String, String>) {
        scenario_started(name);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(scenario))
            .unwrap_or_else(|payload| {
                let panic = payload
                    .downcast_ref::<&str>()
                    .map(|message| (*message).to_owned())
                    .or_else(|| payload.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "non-string panic payload".to_owned());
                Err(format!("panic: {panic}"))
            });
        self.push(name, outcome);
    }

    pub async fn check_async<F>(&mut self, name: &'static str, scenario: F)
    where
        F: Future<Output = Result<String, String>>,
    {
        scenario_started(name);
        self.push(name, scenario.await);
    }

    #[cfg(not(target_family = "wasm"))]
    pub fn failures(&self) -> usize {
        self.results.iter().filter(|result| !result.passed).count()
    }

    pub fn ensure_complete(&self, expected: usize) -> Result<(), String> {
        if self.results.len() == expected {
            Ok(())
        } else {
            Err(format!(
                "scenario registry incomplete: expected {expected}, ran {}",
                self.results.len()
            ))
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ScenarioResult {
    pub name: &'static str,
    pub passed: bool,
    pub details: String,
}

impl ScenarioResult {
    fn pass(name: &'static str, details: String) -> Self {
        Self {
            name,
            passed: true,
            details,
        }
    }

    fn fail(name: &'static str, details: String) -> Self {
        Self {
            name,
            passed: false,
            details,
        }
    }
}

#[cfg(target_family = "wasm")]
pub(crate) fn scenario_started(name: &str) {
    use wasm_bindgen::JsCast as _;

    let global = js_sys::global();
    let Ok(post) = js_sys::Reflect::get(&global, &wasm_bindgen::JsValue::from_str("postMessage"))
    else {
        return;
    };
    let Ok(post) = post.dyn_into::<js_sys::Function>() else {
        return;
    };
    let event = js_sys::Object::new();
    let _ = js_sys::Reflect::set(
        &event,
        &wasm_bindgen::JsValue::from_str("scenario"),
        &wasm_bindgen::JsValue::from_str(name),
    );
    let _ = post.call1(&global, &event);
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn scenario_started(_name: &str) {}

pub fn require(condition: bool, message: impl Into<String>) -> Result<(), String> {
    if condition {
        Ok(())
    } else {
        Err(message.into())
    }
}
