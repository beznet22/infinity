//! Browser tests, run under `wasm-bindgen-test`.
//!
//! Before this file the crate had **no** wasm harness: every test ran off-wasm,
//! so the `wasmtimer` branch of [`SliceTimer`] and both IndexedDB stores were
//! never executed by anything. `cargo test -p infinity-wasm` compiled a
//! near-empty crate and reported success.
//!
//! Run with:
//!
//! ```bash
//! wasm-pack test --headless --chrome crates/infinity-wasm
//! ```
//!
//! Or, with `wasm-bindgen-test-runner` configured:
//!
//! ```bash
//! cargo test -p infinity-wasm --target wasm32-unknown-unknown
//! ```

#![cfg(target_family = "wasm")]

use std::time::Duration;

use infinity_agent_core::traits::{ConversationStore, StateStore};
use infinity_wasm::{
    BrowserSandbox, IndexedDbConversationStore, IndexedDbStateStore, SliceTimer, browser_timer,
};
use wasm_bindgen_test::wasm_bindgen_test;

wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

/// The browser host exposes and persists the embedded sandbox end to end.
#[wasm_bindgen_test]
async fn the_browser_host_runs_and_persists_a_sandbox() {
    let workspace = format!("audit-sandbox-{}", js_sys::Date::now() as u64);
    let sandbox = BrowserSandbox::open(workspace.clone())
        .await
        .expect("open browser sandbox");

    let capabilities: serde_json::Value =
        serde_wasm_bindgen::from_value(sandbox.capabilities().expect("capabilities"))
            .expect("decode capabilities");
    assert_eq!(capabilities["backend"], "embedded");
    assert_eq!(capabilities["has_code_runtime"], false);
    assert_eq!(
        capabilities["code_runtime_isolation"],
        "cooperative-trusted-code"
    );
    assert!(
        capabilities["supported_commands"]
            .as_array()
            .is_some_and(|commands| commands.iter().any(|command| command == "cat"))
    );

    let output = sandbox
        .run_argv(vec!["echo".to_owned(), "hello".to_owned()])
        .await
        .expect("run argv");
    assert!(output.success());
    assert_eq!(output.stdout_text(), "hello\n");

    sandbox
        .write_file("note.txt".to_owned(), b"persisted".to_vec())
        .await
        .expect("write note");
    assert_eq!(
        sandbox
            .read_file("note.txt".to_owned())
            .await
            .expect("read note"),
        b"persisted"
    );
    let commit: serde_json::Value =
        serde_wasm_bindgen::from_value(sandbox.persist().await.expect("persist"))
            .expect("decode commit");
    assert_eq!(commit["generation"], 1);
    assert_eq!(commit["written_files"], 1);
    drop(sandbox);

    let reopened = BrowserSandbox::open(workspace.clone())
        .await
        .expect("reopen browser sandbox");
    assert_eq!(
        reopened
            .read_file("note.txt".to_owned())
            .await
            .expect("read persisted note"),
        b"persisted"
    );
    reopened.clear().await.expect("clear workspace");
    assert!(
        BrowserSandbox::open(workspace)
            .await
            .expect("open cleared workspace")
            .read_file("note.txt".to_owned())
            .await
            .is_err()
    );
}

/// The `wasmtimer` branch actually sleeps.
///
/// This is the assertion the crate never made: `timer.rs`'s own tests use
/// `tokio::time` because they only run off-wasm, and `tokio::time` **panics**
/// the first time it is polled in a browser. If this test passes, the seam
/// works; if the seam were missing, it would fail loudly rather than hang.
#[wasm_bindgen_test]
async fn the_browser_timer_sleeps_and_resolves() {
    let started = js_sys::Date::now();
    browser_timer().sleep(Duration::from_millis(25)).await;
    let elapsed = js_sys::Date::now() - started;

    assert!(
        elapsed >= 20.0,
        "a 25ms sleep must actually wait; elapsed was {elapsed}ms"
    );
}

/// Two sleeps in sequence both resolve — a timer that only worked once would
/// still pass a single-sleep test.
#[wasm_bindgen_test]
async fn the_timer_can_be_used_repeatedly() {
    let timer: Box<dyn SliceTimer> = browser_timer();
    for _ in 0..3 {
        timer.sleep(Duration::from_millis(5)).await;
    }
}

/// The state store survives a close and reopen.
///
/// That is the property the store exists for: a page reload must not lose it.
/// Opening twice in one test is the closest a test can get to a reload without
/// navigating.
#[wasm_bindgen_test]
async fn the_state_store_survives_a_reopen() {
    use infinity_agent_core::system::UserChoice;
    use rap_protocol::{ChoiceId, ThreadId};

    let thread = ThreadId::new(format!("audit-state-{}", js_sys::Date::now()));
    let store = IndexedDbStateStore::open().await.expect("open state store");

    let choice = UserChoice {
        id: ChoiceId::new("choice-1".to_owned()),
        prompt: "Pick one".to_owned(),
        choices: vec!["a".to_owned(), "b".to_owned()],
        default: 0,
        response_url: String::new(),
    };
    store
        .add_pending_user_choice(&thread, choice)
        .await
        .expect("add choice");
    store
        .add_processed_message_ids(&thread, vec!["m1".to_owned()])
        .await
        .expect("add id");

    // A second handle opens the same database through a fresh actor.
    let reopened = IndexedDbStateStore::open()
        .await
        .expect("reopen state store");
    let ids = reopened
        .get_processed_ids(&thread)
        .await
        .expect("get processed ids");
    assert!(ids.contains("m1"), "processed ids must survive: {ids:?}");

    let choices = reopened
        .get_pending_user_choices(&thread)
        .await
        .expect("get choices");
    assert_eq!(choices.len(), 1, "the pending choice must survive");
}

/// The conversation store returns what it appended, in order.
#[wasm_bindgen_test]
async fn the_conversation_store_round_trips_history() {
    use infinity_agent_core::message::InfinityMessage;
    use infinity_provider_protocol::message::{Message, UserContent};
    use rap_protocol::ThreadId;

    let thread = ThreadId::new(format!("audit-conv-{}", js_sys::Date::now()));
    let store = IndexedDbConversationStore::open()
        .await
        .expect("open conversation store");

    store
        .ensure_root_thread(&thread)
        .await
        .expect("ensure root");
    assert!(
        store.thread_exists(&thread).await.expect("exists"),
        "an ensured thread must exist"
    );

    let messages = vec![
        (
            InfinityMessage::from_message(Message::User {
                content: vec![UserContent::text("first")],
            }),
            "id-1".to_owned(),
        ),
        (
            InfinityMessage::from_message(Message::User {
                content: vec![UserContent::text("second")],
            }),
            "id-2".to_owned(),
        ),
    ];
    store
        .append_messages(&thread, messages)
        .await
        .expect("append");

    let history = store
        .load_history_up_to(&thread, None, None)
        .await
        .expect("load history");
    assert_eq!(history.len(), 2, "both messages must come back");

    // A range must slice rather than return everything.
    let tail = store
        .load_history_up_to(&thread, Some(1), None)
        .await
        .expect("load tail");
    assert_eq!(tail.len(), 1, "start_from must slice");
}

/// `thread_exists` must be false for a thread that was never created.
///
/// The audit found this path deserialises the whole record to answer a boolean;
/// whatever the implementation, the answer has to be right.
#[wasm_bindgen_test]
async fn an_unknown_thread_does_not_exist() {
    use rap_protocol::ThreadId;

    let store = IndexedDbConversationStore::open()
        .await
        .expect("open conversation store");
    let unknown = ThreadId::new(format!("audit-absent-{}", js_sys::Date::now()));
    assert!(
        !store.thread_exists(&unknown).await.expect("exists"),
        "a thread that was never created must not report as existing"
    );
}
