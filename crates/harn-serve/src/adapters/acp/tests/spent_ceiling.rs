//! A run over its session ceiling stops there and says so.
//!
//! The ceiling can be crossed by a call the agent loop never sees: a classifier
//! in front of it, or a helper inside a tool. Whatever crosses it, no model is
//! called again, and the run ends naming the ceiling.

use super::event_log_barrier::ResetActiveEventLog;
use super::*;

const HELPERS: &str = r###"
import { agent_capture_events } from "std/agent/events"
import { agent_loop } from "std/agent/loop"
import { with_llm_script } from "std/testing"

fn spends(tokens: int, cost: float) -> dict {
  return {text: "ok", input_tokens: tokens, output_tokens: 0, simulated_cost_usd: cost}
}

fn ask(harness: Harness) -> string {
  return try {
    harness.llm.call("Classify this", nil, {provider: "mock", model: "gpt-4o-mini", max_tokens: 8})
    "answered"
  } catch (error) {
    "refused"
  }
}

fn run(harness: Harness, script: list<dict>, before: fn() -> string, options: dict) {
  with_llm_script(harness.llm, script, { ->
    before()
    const session = "spent-ceiling-" + harness.random.uuid()
    const captured = agent_capture_events(harness.agent, session, fn() {
      return agent_loop(harness, "Inspect the evidence and finish.", nil, {
        provider: "mock", model: "gpt-4o-mini", session_id: session, loop_until_done: true,
        done_sentinel: "##DONE##", max_iterations: 4,
      } + options)
    })
    const stops = captured.events.filter({ event -> event.type == "budget_exhausted" })
    harness.stdio.println(captured.result.status + " " + captured.result.stop_reason
      + " event=" + to_string(stops[0]?.kind) + " events=" + to_string(len(stops))
      + " calls=" + to_string(len(harness.llm.mock_calls())))
  })
}
"###;

const CALLER_CROSSES: &str = r#"
pipeline main(harness: Harness) {
  // A caller in front of the loop crosses the ceiling.
  run(harness, [spends(20, 0.04), spends(2, 0.01), spends(2, 0.01)], { -> ask(harness) }, {})
}
"#;

const LOOP_CROSSES: &str = r#"
pipeline main(harness: Harness) {
  // The loop's own first turn crosses the ceiling.
  run(harness, [spends(20, 0.04), spends(2, 0.01)], { -> "" }, {})
}
"#;

const HELPER_CROSSES: &str = r#"
pipeline main(harness: Harness) {
  // A helper inside a tool crosses it. The next turn first wants a summary.
  const tools = tool_define(tool_registry(), "lookup", "Return evidence", {
    handler: { _args -> "evidence " + ask(harness) },
    parameters: {},
    returns: {type: "string"},
    annotations: {kind: "read"},
  })
  const call = spends(2, 0.01) + {tool_calls: [{id: "lookup_1", name: "lookup", arguments: {}}]}
  run(harness, [call, spends(20, 0.04), spends(2, 0.01), spends(2, 0.01)], { -> "" }, {
    tools: tools, tool_format: "native",
    auto_compact: {enabled: true, token_threshold: 1, keep_last: 1, compact_strategy: "llm"},
  })
}
"#;

async fn run_under(budget: BudgetSpec, main: &str) -> String {
    let _reset = ResetActiveEventLog;
    harn_vm::reset_thread_local_state();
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
            let output =
                session_spend::run_prompt(&request_tx, &mut response_rx, &session_id, 2).await;
            drop(request_tx);
            server.await.expect("ACP channel server task");
            output
        })
        .await
}

fn token_ceiling() -> BudgetSpec {
    BudgetSpec {
        llm_tokens: Some(10),
        ..BudgetSpec::default()
    }
}

fn cost_ceiling() -> BudgetSpec {
    BudgetSpec {
        llm_cost_usd: Some(0.03),
        ..BudgetSpec::default()
    }
}

/// Run `main` under each ceiling and expect the stop to name it after
/// exactly `calls` model calls.
async fn assert_both_ceilings_stop(main: &str, calls: usize) {
    for (budget, limit) in [
        (token_ceiling(), "llm_tokens"),
        (cost_ceiling(), "total_budget_usd"),
    ] {
        assert_eq!(
            run_under(budget, main).await,
            format!("budget_exhausted {limit} event={limit} events=1 calls={calls}"),
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_ceiling_crossed_before_the_loop_stops_it_without_a_call() {
    assert_both_ceilings_stop(CALLER_CROSSES, 1).await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_ceiling_the_loop_crosses_is_named_after_that_call() {
    assert_both_ceilings_stop(LOOP_CROSSES, 1).await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_ceiling_a_helper_crosses_also_refuses_the_summary() {
    assert_both_ceilings_stop(HELPER_CROSSES, 2).await;
}

/// The control: with room left, the same script keeps calling the model.
#[tokio::test(flavor = "current_thread")]
async fn without_a_crossed_ceiling_the_loop_keeps_calling() {
    let output = run_under(
        BudgetSpec {
            llm_tokens: Some(1_000_000),
            llm_cost_usd: Some(1_000.0),
            ..BudgetSpec::default()
        },
        CALLER_CROSSES,
    )
    .await;
    assert!(output.contains("events=0"), "{output}");
    assert!(!output.contains("calls=1"), "{output}");
}
