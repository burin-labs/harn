//! `session/prompt` with `saveOnArrival`: the prompt is stored before any of
//! its turn runs, and the agent loop that answers it adds no second copy.

use super::event_log_barrier::ResetActiveEventLog;
use super::*;
use harn_session_store::{SessionEventKind, SessionStore};

const PIPELINE: &str = r#"import { agent_loop } from "std/agent/loop"
pipeline default(harness: Harness) {
  if prompt == "fail early" {
    throw "preparation failed"
  }
  if prompt == "refuse" {
    harness.agent.register_session_hook("user_prompt_submit", { _ -> {block: true, reason: "refused"} })
  }
  agent_loop(harness, prompt, nil, {provider: "mock", model: "served-proof"})
}
"#;

struct Served {
    dir: tempfile::TempDir,
    request_tx: mpsc::UnboundedSender<serde_json::Value>,
    response_rx: mpsc::UnboundedReceiver<String>,
    session_id: String,
    next_id: u64,
}

impl Served {
    async fn start() -> Self {
        let dir = tempfile::tempdir().expect("project");
        let pipeline = dir.path().join("prompt.harn");
        std::fs::write(&pipeline, PIPELINE).expect("write pipeline");
        let (request_tx, response_rx, _server, session_id) = start_acp_channel_session_with_config(
            AcpServerConfig::for_pipeline(pipeline.to_string_lossy().to_string()),
            serde_json::json!(dir.path()),
        )
        .await;
        Self {
            dir,
            request_tx,
            response_rx,
            session_id,
            next_id: 1,
        }
    }

    async fn prompt(&mut self, text: &str, extra: serde_json::Value) -> serde_json::Value {
        self.request("session/prompt", text, extra).await
    }

    async fn request(
        &mut self,
        method: &str,
        text: &str,
        extra: serde_json::Value,
    ) -> serde_json::Value {
        self.next_id += 1;
        let id = self.next_id;
        let mut params = serde_json::json!({
            "sessionId": self.session_id, "prompt": [{"type": "text", "text": text}],
        });
        for (key, value) in extra.as_object().expect("prompt fields") {
            params[key] = value.clone();
        }
        self.request_tx
            .send(serde_json::json!({
                "jsonrpc": "2.0", "id": id, "method": method, "params": params,
            }))
            .expect("send request");
        loop {
            let message = recv_json(&mut self.response_rx).await;
            if message["method"] == "host/capabilities" {
                reply_empty_result(&self.request_tx, &message);
            } else if message["id"] == id {
                return message;
            }
        }
    }

    /// How many replies of the model are stored.
    async fn replies(&self) -> usize {
        let store = harn_vm::open_canonical_store(self.dir.path()).expect("store");
        let events = store.read_all(&self.session_id).await.expect("events");
        let is_reply = |event: &&harn_session_store::StoredEvent| {
            event.kind == SessionEventKind::Message
                && event.payload["raw_message"]["role"] == "assistant"
        };
        events.iter().filter(is_reply).count()
    }

    /// The text of every stored prompt, oldest first. Messages the harness adds
    /// itself carry no message id.
    async fn stored(&self) -> Vec<String> {
        let store = harn_vm::open_canonical_store(self.dir.path()).expect("store");
        let Ok(events) = store.read_all(&self.session_id).await else {
            return Vec::new();
        };
        events
            .iter()
            .filter(|event| {
                event.kind == SessionEventKind::Message
                    && event.payload["raw_message"]["messageId"].is_string()
            })
            .map(|event| {
                event.payload["raw_message"]["content"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect()
    }
}

struct Reset(#[allow(dead_code)] ResetActiveEventLog);

impl Drop for Reset {
    fn drop(&mut self) {
        harn_vm::llm::clear_cli_llm_mock_mode();
        harn_vm::orchestration::clear_session_hooks();
    }
}

fn isolate() -> Reset {
    harn_vm::reset_thread_local_state();
    let replies = (0..4)
        .map(|_| {
            harn_vm::llm::parse_llm_mock_value(&serde_json::json!({
                "text": "all done", "model": "served-proof", "provider": "mock",
            }))
            .expect("mock reply")
        })
        .collect();
    harn_vm::llm::install_cli_llm_mocks(replies);
    Reset(ResetActiveEventLog)
}

#[tokio::test(flavor = "current_thread")]
async fn a_prompt_is_stored_before_its_turn_and_only_once() {
    let _reset = isolate();
    harn_clock::test_support::with_local_tasks(async {
        let mut served = Served::start().await;

        // Without the field, a turn that ends before its agent loop stores
        // nothing. This control shows the next result comes from the field.
        let plain = served
            .prompt("fail early", serde_json::json!({"messageId": "m0"}))
            .await;
        assert!(plain["error"].is_object(), "{plain}");
        assert!(served.stored().await.is_empty());

        let failed = served
            .prompt(
                "fail early",
                serde_json::json!({"messageId": "m1", "saveOnArrival": true}),
            )
            .await;
        assert!(failed["error"].is_object(), "{failed}");
        assert_eq!(served.stored().await, ["fail early"]);

        let answered = served
            .prompt(
                "answer me",
                serde_json::json!({"messageId": "m2", "saveOnArrival": true}),
            )
            .await;
        assert_eq!(answered["result"]["stopReason"], "end_turn", "{answered}");
        assert_eq!(served.stored().await, ["fail early", "answer me"]);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_registered_prompt_hook_decides_before_anything_is_stored() {
    let _reset = isolate();
    harn_clock::test_support::with_local_tasks(async {
        let mut served = Served::start().await;
        // This turn registers the hook, which then answers every prompt.
        served
            .prompt("refuse", serde_json::json!({"messageId": "m1"}))
            .await;
        served
            .prompt(
                "secret words",
                serde_json::json!({"messageId": "m2", "saveOnArrival": true}),
            )
            .await;
        assert!(served.stored().await.is_empty());
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn save_on_arrival_needs_a_message_id() {
    let _reset = isolate();
    harn_clock::test_support::with_local_tasks(async {
        let mut served = Served::start().await;
        let refused = served
            .prompt("hello", serde_json::json!({"saveOnArrival": true}))
            .await;
        let message = refused["error"]["message"].as_str().unwrap_or_default();
        assert!(message.contains("requires a messageId"), "{refused}");
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_prompt_saved_alone_waits_for_its_turn() {
    let _reset = isolate();
    harn_clock::test_support::with_local_tasks(async {
        let mut served = Served::start().await;
        let params = serde_json::json!({"messageId": "m1"});

        let saved = served
            .request("session/save_prompt", "answer me", params.clone())
            .await;
        assert_eq!(saved["result"]["saved"], true, "{saved}");
        assert_eq!(served.stored().await, ["answer me"]);
        assert_eq!(served.replies().await, 0, "saving starts nothing");

        let answered = served.prompt("answer me", params).await;
        assert_eq!(answered["result"]["stopReason"], "end_turn", "{answered}");
        assert_eq!(served.stored().await, ["answer me"]);
        assert_eq!(served.replies().await, 1);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn saving_alone_lets_a_registered_hook_decide_first() {
    let _reset = isolate();
    harn_clock::test_support::with_local_tasks(async {
        let mut served = Served::start().await;
        served
            .prompt("refuse", serde_json::json!({"messageId": "m1"}))
            .await;
        let left = served
            .request(
                "session/save_prompt",
                "secret words",
                serde_json::json!({"messageId": "m2"}),
            )
            .await;
        assert_eq!(left["result"]["saved"], false, "{left}");
        assert!(served.stored().await.is_empty());
    })
    .await;
}
