//! Native offload boundary for synchronous sandbox work.

use sandbox_core::error::SandboxError;

#[cfg(not(target_family = "wasm"))]
use std::sync::OnceLock;
#[cfg(not(target_family = "wasm"))]
use tokio::sync::Semaphore;

#[cfg(not(target_family = "wasm"))]
const MAX_BLOCKING_TASKS: usize = 32;

#[cfg(not(target_family = "wasm"))]
fn permits() -> &'static Semaphore {
    static PERMITS: OnceLock<Semaphore> = OnceLock::new();
    PERMITS.get_or_init(|| Semaphore::new(MAX_BLOCKING_TASKS))
}

/// Execute bounded blocking work without occupying an async worker.
#[cfg(not(target_family = "wasm"))]
pub(crate) async fn run<T, F>(operation: F) -> Result<T, SandboxError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, SandboxError> + Send + 'static,
{
    let permit = permits()
        .acquire()
        .await
        .map_err(|_| SandboxError::Other("sandbox blocking-work limiter is closed".to_owned()))?;
    let outcome = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        operation()
    })
    .await
    .map_err(|error| SandboxError::Other(format!("sandbox blocking task failed: {error}")))?;
    outcome
}

/// Execute directly on single-threaded browser hosts.
#[cfg(target_family = "wasm")]
pub(crate) async fn run<T, F>(operation: F) -> Result<T, SandboxError>
where
    F: FnOnce() -> Result<T, SandboxError>,
{
    operation()
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn blocking_work_is_capped() {
        let active = Arc::new(AtomicUsize::new(0));
        let maximum = Arc::new(AtomicUsize::new(0));
        let mut tasks = Vec::new();
        for _ in 0..64 {
            let active = Arc::clone(&active);
            let maximum = Arc::clone(&maximum);
            tasks.push(tokio::spawn(async move {
                run(move || {
                    let current = active.fetch_add(1, Ordering::SeqCst) + 1;
                    maximum.fetch_max(current, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(20));
                    active.fetch_sub(1, Ordering::SeqCst);
                    Ok(())
                })
                .await
            }));
        }
        for task in tasks {
            task.await
                .expect("bug: blocking task panicked")
                .expect("bug: blocking run failed");
        }
        let maximum = maximum.load(Ordering::SeqCst);
        assert!(
            maximum <= MAX_BLOCKING_TASKS,
            "observed {maximum} blocking tasks"
        );
        assert!(maximum > 1, "the test did not exercise concurrency");
    }
}
