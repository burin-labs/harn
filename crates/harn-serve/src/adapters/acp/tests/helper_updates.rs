//! A client hears about each change of a helper agent exactly once, in the
//! published form, whoever started the helper.

use std::collections::BTreeMap;

use super::*;

/// `plain` is a background helper. `outer` is one too, and its tool starts
/// `inner`, a helper of a helper.
const WAITED: &str = r#"
import "std/agents"
import { llm_text, with_llm_script, with_nested_execution_budget } from "std/testing"

fn helper(harness: Harness, name: string, options: dict) {
  const handle = sub_agent_run(
    harness,
    name + " task",
    {name: name, provider: "mock", background: true, tool_format: "native", max_iterations: 2} + options,
  )
  return wait_agent(harness.agent, handle)
}

pipeline default(harness: Harness, task: unknown) {
  const tools = tool_define(
    tool_registry(),
    "delegate",
    "Start another helper",
    {
      handler: { _args -> helper(harness, "inner", {}).status },
      parameters: {},
      returns: {type: "string"},
    },
  )
  with_llm_script(
    harness.llm,
    [
      llm_text("plain done"),
      {tool_calls: [{id: "call_1", name: "delegate", arguments: {}}]},
      llm_text("inner done"),
      llm_text("outer done"),
    ],
    { ->
      with_nested_execution_budget(
        6,
        { ->
          helper(harness, "plain", {})
          helper(harness, "outer", {tools: tools, allowed_tools: ["delegate"]})
        },
      )
    },
  )
}
"#;

/// The answer ends while the helper still works.
const LATE: &str = r#"
import "std/agents"

pipeline default(harness: Harness, task: unknown) {
  sub_agent_run(
    harness,
    "late task",
    {name: "late", provider: "mock", background: true, max_iterations: 1},
  )
}
"#;

type Change = (String, String);

#[derive(Default)]
struct Heard {
    /// How often each change arrived in the published form.
    published: BTreeMap<Change, usize>,
    /// Every update in another form.
    other: Vec<serde_json::Value>,
    after_answer: Vec<Change>,
}

fn change(name: &str, event: &str) -> Change {
    (name.to_string(), event.to_string())
}

fn once_each(names: &[&str]) -> BTreeMap<Change, usize> {
    names
        .iter()
        .flat_map(|name| ["WorkerSpawned", "WorkerCompleted"].map(|event| (change(name, event), 1)))
        .collect()
}

/// Run `source` for one prompt and listen until the answer and `last` arrived,
/// then until the server has closed its output.
async fn listen(source: &str, last: Change) -> Heard {
    let dir = tempfile::tempdir().expect("tempdir");
    let pipeline = dir.path().join("helpers.harn");
    std::fs::write(&pipeline, source).expect("write pipeline");
    let (request_tx, mut response_rx, server, session_id) = start_acp_code_session_with_config(
        AcpServerConfig::for_pipeline(pipeline.to_string_lossy().to_string()),
        serde_json::json!(dir.path()),
    )
    .await;
    request_tx
        .send(serde_json::json!({
            "jsonrpc": "2.0", "id": 3, "method": "session/prompt",
            "params": {
                "sessionId": session_id,
                "prompt": [{"type": "text", "text": "go"}],
            },
        }))
        .expect("send session/prompt");

    let mut heard = Heard::default();
    let mut answered = false;
    while !answered || !heard.published.contains_key(&last) {
        let message = recv_json(&mut response_rx).await;
        if message["method"] == "host/capabilities" {
            reply_empty_result(&request_tx, &message);
        } else if message["id"] == 3 {
            assert!(message["result"].is_object(), "{message}");
            answered = true;
        } else {
            heard.note(&message, answered);
        }
    }
    drop(request_tx);
    server.await.expect("ACP channel server task");
    while let Ok(line) = response_rx.try_recv() {
        let message = serde_json::from_str(&line).expect("ACP JSON line");
        heard.note(&message, answered);
    }
    heard
}

impl Heard {
    fn note(&mut self, message: &serde_json::Value, answered: bool) {
        let update = &message["params"]["update"];
        if update["sessionUpdate"] != "worker_update" {
            return;
        }
        let harn = &update["_meta"]["harn"];
        let (Some(name), Some(event)) = (harn["workerName"].as_str(), harn["event"].as_str())
        else {
            self.other.push(update["content"]["status"].clone());
            return;
        };
        let change = change(name, event);
        if answered {
            self.after_answer.push(change.clone());
        }
        *self.published.entry(change).or_default() += 1;
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_client_hears_about_each_helper_change_once() {
    harn_clock::test_support::with_local_tasks(async {
        let heard = listen(WAITED, change("outer", "WorkerCompleted")).await;
        assert_eq!(
            (heard.published, heard.other),
            (once_each(&["plain", "outer", "inner"]), Vec::new()),
        );
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_client_hears_once_that_a_helper_ended_after_the_answer() {
    harn_clock::test_support::with_local_tasks(async {
        let ended = change("late", "WorkerCompleted");
        let heard = listen(LATE, ended.clone()).await;
        assert!(
            heard.after_answer.contains(&ended),
            "the helper must outlast the answer: {:?}",
            heard.published
        );
        assert_eq!(
            (heard.published, heard.other),
            (once_each(&["late"]), Vec::new()),
        );
    })
    .await;
}
