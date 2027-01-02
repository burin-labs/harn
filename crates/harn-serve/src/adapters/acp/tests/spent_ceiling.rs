//! A run over its session ceiling stops there and says so.
//!
//! The ceiling can be crossed by a call the agent loop never sees: a classifier
//! in front of it, or a helper inside a tool. Whatever crosses it, no model is
//! called again, and the run ends naming the ceiling.

use super::event_log_barrier::ResetActiveEventLog;
use super::session_spend::{install_mocks, run_prompt};
use super::*;

const HELPERS: &str = r###"
import { agent_capture_events } from "std/agent/events"
import { agent_loop } from "std/agent/loop"

fn ask(harness: Harness) -> string {
  return try {
    harness.llm.call("Classify this", nil, {provider: "mock", model: "gpt-4o-mini", max_tokens: 8})
    "answered"
  } catch (error) {
    "refused"
  }
}

fn run(harness: Harness, before: fn() -> string, options: dict) {
  before()
  const session = "spent-ceiling-" + harness.random.uuid()
  const captured = agent_capture_events(harness.agent, session, fn() {
    return agent_loop(harness, "Inspect the evidence and finish.", nil, {
      provider: "mock", model: "gpt-4o-mini", session_id: session, loop_until_done: true,
      done_sentinel: "##DONE##", max_iterations: 4, max_nudges: 9,
    } + options)
  })
  const stops = captured.events.filter({ event -> event.type == "budget_exhausted" })
  harness.stdio.println(captured.result.status + " " + to_string(captured.result.stop_reason)
    + " event=" + to_string(stops[0]?.kind) + " events=" + to_string(len(stops))
    + " calls=" + to_string(len(harness.llm.mock_calls())))
}
"###;

/// A caller in front of the loop crosses the ceiling.
const CALLER_CROSSES: &str = r"
pipeline main(harness: Harness) {
  run(harness, { -> ask(harness) }, {})
}
";

/// The loop's own first turn crosses the ceiling.
const LOOP_CROSSES: &str = r#"
pipeline main(harness: Harness) {
  run(harness, { -> "" }, {})
}
"#;

/// A helper inside a tool crosses it. The next turn first wants a summary.
const HELPER_CROSSES: &str = r#"
pipeline main(harness: Harness) {
  const tools = tool_define(tool_registry(), "lookup", "Return evidence", {
    handler: { _args -> "evidence " + ask(harness) },
    parameters: {},
    returns: {type: "string"},
    annotations: {kind: "read"},
  })
  run(harness, { -> "" }, {
    tools: tools, tool_format: "native",
    auto_compact: {enabled: true, token_threshold: 1, keep_last: 1, compact_strategy: "llm"},
  })
}
"#;

fn reply(tokens: i64, cost: f64) -> serde_json::Value {
    serde_json::json!({
        "text": "ok", "model": "gpt-4o-mini", "provider": "mock",
        "input_tokens": tokens, "output_tokens": 0, "simulated_cost_usd": cost,
    })
}

fn lookup_call() -> serde_json::Value {
    let mut call = reply(2, 0.01);
    call["tool_calls"] = serde_json::json!([{"id": "lookup_1", "name": "lookup", "arguments": {}}]);
    call
}

/// Run `main` with `script` as the model's first replies. Small replies follow,
/// so a run that wrongly goes on is counted instead of failing for want of one.
async fn run_under(budget: BudgetSpec, main: &str, script: &[serde_json::Value]) -> String {
    let _reset = ResetActiveEventLog;
    harn_vm::reset_thread_local_state();
    let small = reply(2, 0.01);
    let _mocks = install_mocks(script.iter().chain(std::iter::repeat_n(&small, 12)));
    let dir = tempfile::tempdir().expect("tempdir");
    let project = dir.path().join("project");
    std::fs::create_dir_all(project.join(".harn")).expect("project state dir");
    let pipeline = project.join("spent.harn");
    std::fs::write(&pipeline, format!("{HELPERS}{main}")).expect("write pipeline");
    let config =
        AcpServerConfig::new(Some(pipeline.to_string_lossy().into_owned())).with_budget(budget);
    tokio::task::LocalSet::new()
        .run_until(async {
            let (request_tx, mut response_rx, server, session_id) =
                start_acp_channel_session_with_config(config, serde_json::json!(project)).await;
            let output = run_prompt(&request_tx, &mut response_rx, &session_id, 2).await;
            drop(request_tx);
            server.await.expect("ACP channel server task");
            output
        })
        .await
}

/// Run `main` under each ceiling and expect the stop to name it after
/// exactly `calls` model calls.
async fn assert_both_ceilings_stop(main: &str, script: &[serde_json::Value], calls: usize) {
    let tokens = BudgetSpec {
        llm_tokens: Some(10),
        ..BudgetSpec::default()
    };
    let cost = BudgetSpec {
        llm_cost_usd: Some(0.03),
        ..BudgetSpec::default()
    };
    let mut seen = Vec::new();
    for budget in [tokens, cost] {
        seen.push(run_under(budget, main, script).await);
    }
    let expected = ["llm_tokens", "total_budget_usd"]
        .map(|limit| format!("budget_exhausted {limit} event={limit} events=1 calls={calls}"));
    assert_eq!(seen, expected);
}

#[tokio::test(flavor = "current_thread")]
async fn a_ceiling_crossed_before_the_loop_stops_it_without_a_call() {
    assert_both_ceilings_stop(CALLER_CROSSES, &[reply(20, 0.04)], 1).await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_ceiling_the_loop_crosses_is_named_after_that_call() {
    assert_both_ceilings_stop(LOOP_CROSSES, &[reply(20, 0.04)], 1).await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_ceiling_a_helper_crosses_also_refuses_the_summary() {
    assert_both_ceilings_stop(HELPER_CROSSES, &[lookup_call(), reply(20, 0.04)], 2).await;
}

/// The control: with room left, the same script runs on to its step limit.
#[tokio::test(flavor = "current_thread")]
async fn without_a_crossed_ceiling_the_loop_keeps_calling() {
    let roomy = BudgetSpec {
        llm_tokens: Some(1_000_000),
        llm_cost_usd: Some(1_000.0),
        ..BudgetSpec::default()
    };
    let output = run_under(roomy, CALLER_CROSSES, &[reply(20, 0.04)]).await;
    assert!(
        output.starts_with("budget_exhausted max_iterations event=max_iterations events=1"),
        "{output}"
    );
    assert!(!output.ends_with("calls=1"), "{output}");
}
