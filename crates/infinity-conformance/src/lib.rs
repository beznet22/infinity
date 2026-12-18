//! Cross-platform host conformance scenarios.
//!
//! The scenario logic is platform-neutral: it drives the real
//! `infinity-agent-core` runtime with a deterministic streaming provider and a
//! synchronous tool. Native runs use the in-memory stores; the browser run
//! swaps in the IndexedDB stores. This is deliberately a conformance suite,
//! not a full consumer host.

use std::future::Future;
use std::sync::Arc;

use async_trait::async_trait;
use infinity_agent_core::message::InfinityMessage;
#[cfg(not(target_family = "wasm"))]
use infinity_agent_core::stores::{InMemoryConversationStore, InMemoryStateStore};
use infinity_agent_core::system::local::ChannelSender;
use infinity_agent_core::system::{AgentEvent, AgentSystemBuilder, StaticModel};
use infinity_agent_core::tools::{Tool, ToolContext};
use infinity_agent_core::traits::{ConversationStore, StateStore};
use infinity_provider_protocol::{
    AssistantContent, ModelEntry, SingleModelProvider, ToolResult, ToolResultContent, Usage,
    UserContent, mock::MockModelController, mock::mock_model,
};
use rap_protocol::{ProviderCallId, ToolCallId};
use serde::Serialize;

const MODEL_ID: &str = "conformance-model";
const FINAL_TEXT: &str = "conformance-final";
const TOOL_NAME: &str = "conformance_echo";
const TOOL_RESULT: &str = "conformance-tool-result";

#[derive(Debug, Serialize)]
pub struct Check {
    pub name: &'static str,
    pub passed: bool,
    pub detail: String,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub platform: &'static str,
    pub checks: Vec<Check>,
}

impl Report {
    fn new() -> Self {
        Self {
            platform: platform_name(),
            checks: Vec::new(),
        }
    }

    async fn check<F>(&mut self, name: &'static str, scenario: F)
    where
        F: Future<Output = Result<String, String>>,
    {
        match scenario.await {
            Ok(detail) => self.checks.push(Check {
                name,
                passed: true,
                detail,
            }),
            Err(detail) => self.checks.push(Check {
                name,
                passed: false,
                detail,
            }),
        }
    }

    pub fn passed(&self) -> bool {
        self.checks.iter().all(|check| check.passed)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("bug: conformance report is serializable")
    }
}

fn platform_name() -> &'static str {
    if cfg!(target_family = "wasm") {
        "wasm"
    } else if cfg!(target_os = "android") {
        "android"
    } else {
        std::env::consts::OS
    }
}

fn model_source() -> (StaticModel, MockModelController) {
    let (model, controller) = mock_model();
    let entry = ModelEntry {
        model_id: MODEL_ID.to_owned(),
        display_name: "Conformance model".to_owned(),
        context_window: 8_192,
        max_output_tokens: Some(512),
        supports_image_input: false,
    };
    let provider = SingleModelProvider::new(entry.clone(), model);
    (
        StaticModel::from_entry(Arc::new(provider), &entry),
        controller,
    )
}

struct EchoTool;

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl Tool<ChannelSender> for EchoTool {
    fn name(&self) -> &str {
        TOOL_NAME
    }

    fn description(&self) -> &str {
        "Conformance synchronous tool."
    }

    fn parameters(&self) -> serde_json::Value {
        serde_json::json!({"type": "object", "properties": {}})
    }

    async fn execute(
        &self,
        _args: serde_json::Value,
        _id: ToolCallId,
        _call_id: Option<ProviderCallId>,
        _context: &ToolContext<ChannelSender>,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        Err("conformance tool must execute synchronously".into())
    }

    fn supports_sync(&self) -> bool {
        true
    }

    async fn execute_synchronous(
        &self,
        _args: &serde_json::Value,
        id: &ToolCallId<str>,
        call_id: Option<&ProviderCallId<str>>,
        _context: &ToolContext<ChannelSender>,
    ) -> Option<ToolResult> {
        Some(ToolResult {
            id: id.as_str().to_owned(),
            call_id: call_id.map(|value| value.as_str().to_owned()),
            content: vec![ToolResultContent::text(TOOL_RESULT)],
        })
    }
}

async fn streaming_turn<C, S>(conversation: C, state: S) -> Result<String, String>
where
    C: ConversationStore + 'static,
    S: StateStore + 'static,
{
    let (model, mut controller) = model_source();
    let system = AgentSystemBuilder::new_local(conversation.clone(), state, model).start();
    let mut handle = system.thread_builder().launch().await;

    let drive = tokio::task::spawn_local(async move {
        let request = controller.next_request().await;
        if request.chat_history.len() != 1 {
            panic!(
                "streaming request history length: {}",
                request.chat_history.len()
            );
        }
        controller.send_text("conformance-");
        controller.send_text("final");
        controller.finish_with_usage(Some(Usage {
            input_tokens: 11,
            output_tokens: 5,
            total_tokens: 16,
            cached_input_tokens: 3,
        }));
    });

    handle
        .send_user_text("hello")
        .await
        .map_err(|error| format!("send: {error}"))?;

    let mut text = String::new();
    let usage = loop {
        match handle.recv().await {
            Some(AgentEvent::TextChunk { text: chunk }) => text.push_str(&chunk),
            Some(AgentEvent::CompletionFinished { usage }) => break usage,
            Some(_) => {}
            None => return Err("event stream ended before completion".to_owned()),
        }
    };
    drive
        .await
        .map_err(|error| format!("model driver: {error}"))?;

    if text != FINAL_TEXT {
        return Err(format!("streamed text mismatch: {text:?}"));
    }
    let usage = usage.ok_or_else(|| "completion did not report usage".to_owned())?;
    if usage.total_tokens != 16 || usage.cached_input_tokens != 3 {
        return Err(format!("usage mismatch: {usage:?}"));
    }

    let thread_id = handle.thread_id().to_owned();
    let history = conversation
        .load_history_up_to(&thread_id, None, None)
        .await
        .map_err(|error| format!("load history: {error}"))?;
    if history.len() != 2 {
        return Err(format!("history length: {}", history.len()));
    }
    if assistant_text(history.last().expect("history is non-empty")) != Some(FINAL_TEXT) {
        return Err(format!("final assistant message missing: {history:?}"));
    }

    let replayed = system
        .thread_handle(&thread_id)
        .await
        .map_err(|error| format!("attach: {error}"))?
        .ok_or_else(|| "thread disappeared after completion".to_owned())?;
    if replayed.replay().history.len() != 2 {
        return Err(format!(
            "replay history length: {}",
            replayed.replay().history.len()
        ));
    }

    Ok(format!(
        "events streamed, usage total={}, history={}, replay={}",
        usage.total_tokens,
        history.len(),
        replayed.replay().history.len()
    ))
}

async fn tool_round_trip<C, S>(conversation: C, state: S) -> Result<String, String>
where
    C: ConversationStore + 'static,
    S: StateStore + 'static,
{
    let (model, mut controller) = model_source();
    let system = AgentSystemBuilder::new_local(conversation.clone(), state, model)
        .tools(vec![Box::new(EchoTool) as Box<dyn Tool<ChannelSender>>])
        .start();
    let mut handle = system.thread_builder().launch().await;

    let drive = tokio::task::spawn_local(async move {
        let first = controller.next_request().await;
        if !first.tools.iter().any(|tool| tool.name == TOOL_NAME) {
            panic!("tool definition missing from first request");
        }
        controller.send_tool_call("conformance-call-1", TOOL_NAME, serde_json::json!({}));
        controller.finish();
        let second = controller.next_request().await;
        let has_result = second.chat_history.iter().any(|message| {
            matches!(
                message,
                infinity_provider_protocol::Message::User { content }
                    if content.iter().any(|block| matches!(
                        block,
                        UserContent::ToolResult(result)
                            if result.content.iter().any(|part| matches!(
                                part,
                                ToolResultContent::Text(text) if text.text == TOOL_RESULT
                            ))
                    ))
            )
        });
        if !has_result {
            panic!("tool result missing from second model request");
        }
        controller.send_text(FINAL_TEXT);
        controller.finish_with_usage(Some(Usage {
            input_tokens: 20,
            output_tokens: 2,
            total_tokens: 22,
            cached_input_tokens: 0,
        }));
    });

    handle
        .send_user_text("use the tool")
        .await
        .map_err(|error| format!("send: {error}"))?;

    let mut text = String::new();
    let mut tool_call_seen = false;
    let mut tool_result_seen = false;
    loop {
        match handle.recv().await {
            Some(AgentEvent::TextChunk { text: chunk }) => text.push_str(&chunk),
            Some(AgentEvent::ToolCall { name, .. }) => {
                if name != TOOL_NAME {
                    return Err(format!("unexpected tool call: {name}"));
                }
                tool_call_seen = true;
            }
            Some(AgentEvent::ToolResult { segments }) => {
                if !segments.iter().any(|segment| {
                    matches!(segment, rap_protocol::DisplaySegment::Text(text) if text == TOOL_RESULT)
                }) {
                    return Err(format!("tool result event mismatch: {segments:?}"));
                }
                tool_result_seen = true;
            }
            Some(AgentEvent::CompletionFinished { .. }) => break,
            Some(_) => {}
            None => return Err("event stream ended before the tool round finished".to_owned()),
        }
    }
    drive
        .await
        .map_err(|error| format!("model driver: {error}"))?;

    if !tool_call_seen || !tool_result_seen {
        return Err(format!(
            "tool events missing: call={tool_call_seen} result={tool_result_seen}"
        ));
    }
    if text != FINAL_TEXT {
        return Err(format!("final text mismatch: {text:?}"));
    }

    let thread_id = handle.thread_id().to_owned();
    let history = conversation
        .load_history_up_to(&thread_id, None, None)
        .await
        .map_err(|error| format!("load history: {error}"))?;
    let has_call = history
        .iter()
        .any(|message| matches!(message, InfinityMessage::ToolCall { .. }));
    let has_result = history
        .iter()
        .any(|message| matches!(message, InfinityMessage::ToolResult { result, .. } if tool_result_text(result) == Some(TOOL_RESULT)));
    if !has_call || !has_result {
        return Err(format!(
            "persisted tool round incomplete: call={has_call} result={has_result} history={history:?}"
        ));
    }

    Ok(format!(
        "two completion rounds, tool call/result persisted, history={}",
        history.len()
    ))
}

async fn interrupt_turn<C, S>(conversation: C, state: S) -> Result<String, String>
where
    C: ConversationStore + 'static,
    S: StateStore + 'static,
{
    let (model, mut controller) = model_source();
    let system = AgentSystemBuilder::new_local(conversation, state, model).start();
    let mut handle = system.thread_builder().launch().await;

    let drive = tokio::task::spawn_local(async move {
        let _first = controller.next_request().await;
        controller.send_text("partial");
        let second = controller.next_request().await;
        let interrupted = second.chat_history.iter().any(|message| {
            matches!(
                message,
                infinity_provider_protocol::Message::User { content }
                    if content.iter().any(|block| matches!(
                        block,
                        UserContent::Text(text) if text.text.contains("<interrupt>")
                    ))
            )
        });
        if !interrupted {
            panic!("interrupt marker missing from the second model request");
        }
        controller.send_text("after-interrupt");
        controller.finish();
    });

    handle
        .send_user_text("first")
        .await
        .map_err(|error| format!("first send: {error}"))?;

    loop {
        match handle.recv().await {
            Some(AgentEvent::TextChunk { .. }) => break,
            Some(_) => {}
            None => return Err("event stream ended before partial text".to_owned()),
        }
    }

    handle
        .send_user_text("stop")
        .await
        .map_err(|error| format!("interrupt send: {error}"))?;

    let mut text = String::new();
    loop {
        match handle.recv().await {
            Some(AgentEvent::TextChunk { text: chunk }) => text.push_str(&chunk),
            Some(AgentEvent::CompletionFinished { .. }) => {
                if text == "after-interrupt" {
                    break;
                }
            }
            Some(_) => {}
            None => return Err("event stream ended before interrupted turn completed".to_owned()),
        }
    }
    drive
        .await
        .map_err(|error| format!("model driver: {error}"))?;

    if text != "after-interrupt" {
        return Err(format!("post-interrupt text mismatch: {text:?}"));
    }
    Ok("user text interrupted the active stream and restarted a completion".to_owned())
}

fn assistant_text(message: &InfinityMessage) -> Option<&str> {
    match message {
        InfinityMessage::Assistant {
            content: AssistantContent::Text(text),
        } => Some(&text.text),
        _ => None,
    }
}

fn tool_result_text(result: &ToolResult) -> Option<&str> {
    result.content.iter().find_map(|content| match content {
        ToolResultContent::Text(text) => Some(text.text.as_str()),
        ToolResultContent::Image(_) => None,
    })
}

async fn run_scenarios<C, S>(conversation: C, state: S) -> Report
where
    C: ConversationStore + 'static,
    S: StateStore + 'static,
{
    let mut report = Report::new();
    report
        .check(
            "streaming_turn",
            streaming_turn(conversation.clone(), state.clone()),
        )
        .await;
    report
        .check(
            "tool_round_trip",
            tool_round_trip(conversation.clone(), state.clone()),
        )
        .await;
    report
        .check("interrupt_turn", interrupt_turn(conversation, state))
        .await;
    report
}

/// Run the native conformance suite (desktop and Android).
#[cfg(not(target_family = "wasm"))]
pub async fn run_native() -> Report {
    tokio::task::LocalSet::new()
        .run_until(run_scenarios(
            InMemoryConversationStore::new(),
            InMemoryStateStore::new(),
        ))
        .await
}

/// Run the browser conformance suite against the durable IndexedDB stores.
#[cfg(target_family = "wasm")]
pub async fn run_wasm() -> Report {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let conversation = infinity_wasm::IndexedDbConversationStore::open()
                .await
                .expect("open IndexedDB conversation store");
            let state = infinity_wasm::IndexedDbStateStore::open()
                .await
                .expect("open IndexedDB state store");
            run_scenarios(conversation, state).await
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_reports_failure() {
        let report = Report {
            platform: "test",
            checks: vec![Check {
                name: "scenario",
                passed: false,
                detail: "boom".to_owned(),
            }],
        };
        assert!(!report.passed());
        assert!(report.to_json().contains("\"passed\": false"));
    }
}
