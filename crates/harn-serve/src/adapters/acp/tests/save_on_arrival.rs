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
  if prompt == "stop halfway" {
    const tools = tool_define(tool_registry(), "inspect", "Inspect a path.", {
      handler: { _args -> "looked" },
      parameters: {},
      returns: {type: "string"},
      annotations: {kind: "read", side_effect_level: "read_only"},
    })
    agent_loop(harness, prompt, nil, {provider: "mock", model: "served-proof", tools: tools})
    return
  }
  const options = {provider: "mock", model: "served-proof"}
  const content = harness.runtime.prompt_content()
  // One text file alone opens the loop as text, as a pipeline may do.
  const listed = len(content) > 1 || (len(content) == 1 && content[0].type != "text")
  const attached = if listed { {initial_user_content: content} } else { {} }
  agent_loop(harness, prompt, nil, options + attached)
  if harness.fs.exists("show-request") {
    harness.stdio.println("requests:" + json_stringify(harness.llm.mock_calls()))
  }
}
"#;

struct Served {
    dir: tempfile::TempDir,
    request_tx: mpsc::UnboundedSender<serde_json::Value>,
    response_rx: mpsc::UnboundedReceiver<String>,
    session_id: String,
    next_id: u64,
    printed: String,
}

impl Served {
    async fn start() -> Self {
        Self::start_in(tempfile::tempdir().expect("project"), false).await
    }

    /// End this server and everything it holds in memory, and open the same
    /// session in a new one.
    async fn restart(self) -> Self {
        let Self {
            dir, session_id, ..
        } = self;
        harn_vm::agent_sessions::reset_session_store();
        let mut next = Self::start_in(dir, false).await;
        let params = serde_json::json!({
            "sessionId": session_id, "cwd": next.dir.path(),
            "environmentPolicy": {"kind": "isolated", "grants": []},
        });
        let loaded = next.send("session/load", params).await;
        assert!(loaded["result"].is_object(), "{loaded}");
        next.session_id = session_id;
        next
    }

    async fn start_in(dir: tempfile::TempDir, checkpoints: bool) -> Self {
        let pipeline = dir.path().join("prompt.harn");
        std::fs::write(&pipeline, PIPELINE).expect("write pipeline");
        let (request_tx, response_rx, _server, session_id) = start_acp_channel_session_with_params(
            AcpServerConfig::for_pipeline(pipeline.to_string_lossy().to_string()),
            serde_json::json!({
                "cwd": dir.path(), "workspaceCheckpoint": checkpoints,
                "environmentPolicy": {"kind": "isolated", "grants": []},
            }),
        )
        .await;
        Self {
            dir,
            request_tx,
            response_rx,
            session_id,
            next_id: 1,
            printed: String::new(),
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
        let mut params = serde_json::json!({
            "sessionId": self.session_id, "prompt": [{"type": "text", "text": text}],
        });
        for (key, value) in extra.as_object().expect("prompt fields") {
            params[key] = value.clone();
        }
        self.send(method, params).await
    }

    async fn send(&mut self, method: &str, params: serde_json::Value) -> serde_json::Value {
        self.next_id += 1;
        let id = self.next_id;
        self.request_tx
            .send(serde_json::json!({
                "jsonrpc": "2.0", "id": id, "method": method, "params": params,
            }))
            .expect("send request");
        loop {
            let message = recv_json(&mut self.response_rx).await;
            let update = &message["params"]["update"];
            if update["sessionUpdate"] == "agent_message_chunk" {
                self.printed += update["content"]["text"].as_str().unwrap_or_default();
            }
            if message["method"] == "host/capabilities" {
                reply_empty_result(&self.request_tx, &message);
            } else if message["id"] == id {
                return message;
            }
        }
    }

    async fn take_back(&mut self, message_id: &str) -> serde_json::Value {
        let params = serde_json::json!({"sessionId": self.session_id, "messageId": message_id});
        self.send("session/truncate", params).await
    }

    /// The unanswered prompt Harn names when a client returns to the session.
    async fn unanswered(&mut self) -> serde_json::Value {
        let params = serde_json::json!({"sessionId": self.session_id, "cwd": self.dir.path()});
        let resumed = self.send("session/resume", params).await;
        assert!(resumed["result"].is_object(), "{resumed}");
        resumed["result"]["unansweredMessageId"].clone()
    }

    async fn cut_before(&mut self, message_id: &str) -> serde_json::Value {
        let params =
            serde_json::json!({"sessionId": self.session_id, "beforeMessageId": message_id});
        self.send("session/truncate", params).await
    }

    /// Send `text` under `message_id`, and return the user messages the model
    /// was given for it.
    async fn given_for(&mut self, text: &str, message_id: &str) -> String {
        let marker = self.dir.path().join("show-request");
        std::fs::write(&marker, "").expect("marker");
        self.printed.clear();
        let params = serde_json::json!({"messageId": message_id});
        let answered = self.prompt(text, params).await;
        assert_eq!(answered["result"]["stopReason"], "end_turn", "{answered}");
        std::fs::remove_file(&marker).expect("remove marker");
        self.seen().to_string()
    }

    /// The user messages of the last request the model was given.
    fn seen(&self) -> serde_json::Value {
        let (_, calls) = self.printed.split_once("requests:").expect("the requests");
        let mut calls = serde_json::Deserializer::from_str(calls).into_iter();
        let calls: serde_json::Value = calls.next().expect("requests").expect("valid JSON");
        let last = calls
            .as_array()
            .and_then(|calls| calls.last())
            .expect("a request");
        let messages = last["messages"].as_array().expect("messages");
        let mine = messages.iter().filter(|message| message["role"] == "user");
        mine.map(|message| message["content"].clone()).collect()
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

    /// The text of every stored prompt, oldest first.
    async fn stored(&self) -> Vec<String> {
        let contents = self.stored_contents().await;
        let text = |content: &serde_json::Value| content.as_str().unwrap_or_default().to_string();
        contents.iter().map(text).collect()
    }

    /// The content of every stored prompt. Messages the harness adds itself
    /// carry no message id.
    async fn stored_contents(&self) -> Vec<serde_json::Value> {
        let store = harn_vm::open_canonical_store(self.dir.path()).expect("store");
        let Ok(events) = store.read_all(&self.session_id).await else {
            return Vec::new();
        };
        events
            .iter()
            .filter(|event| event.kind == SessionEventKind::Message)
            .map(|event| &event.payload["raw_message"])
            .filter(|message| message["messageId"].is_string())
            .map(|message| message["content"].clone())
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
    let replies = (0..16)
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
        assert_eq!(saved["result"]["messageIndex"], 0, "{saved}");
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

#[tokio::test(flavor = "current_thread")]
async fn a_turn_after_a_restart_continues_the_saved_prompt_without_the_field() {
    let _reset = isolate();
    harn_clock::test_support::with_local_tasks(async {
        let mut served = Served::start().await;
        let params = serde_json::json!({"messageId": "m1"});
        let saved = served
            .request("session/save_prompt", "answer me", params.clone())
            .await;
        assert_eq!(saved["result"]["saved"], true, "{saved}");

        let mut served = served.restart().await;
        assert_eq!(served.stored().await, ["answer me"]);
        let answered = served.prompt("answer me", params).await;

        assert_eq!(answered["result"]["stopReason"], "end_turn", "{answered}");
        assert_eq!(served.stored().await, ["answer me"]);
        assert_eq!(served.replies().await, 1);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_recording_replays_a_saved_prompt_that_never_got_its_turn() {
    use harn_vm::run_tape::{start_recording, RecordingLevel, TAPE_FILE_NAME};
    let _reset = isolate();
    let tapes = tempfile::tempdir().expect("recordings");
    let recording = start_recording(tapes.path(), RecordingLevel::Full, None)
        .expect("start recording")
        .expect("recording");
    harn_clock::test_support::with_local_tasks(async {
        let mut served = Served::start().await;
        let saved = served
            .request(
                "session/save_prompt",
                "never answered",
                serde_json::json!({"messageId": "m1"}),
            )
            .await;
        assert_eq!(saved["result"]["saved"], true, "{saved}");
        let answered = served
            .prompt("next", serde_json::json!({"messageId": "m2"}))
            .await;
        assert_eq!(answered["result"]["stopReason"], "end_turn", "{answered}");
        let recorded = served.stored().await;
        assert_eq!(recorded, ["never answered", "next"]);
        drop(recording);

        let tape = harn_vm::testbench::tape::EventTape::load(&tapes.path().join(TAPE_FILE_NAME))
            .expect("tape");
        let inputs = super::super::replay_inputs::replay_requests(&tape).expect("reproducible");
        let mut replay = Served::start().await;
        let sessions = [(served.session_id.clone(), replay.session_id.clone())].into();
        // The new server has already done `initialize` and `session/new`.
        for input in &inputs[2..] {
            let params = input.params("", &sessions).expect("replay parameters");
            replay.send(input.method(), params).await;
        }
        assert_eq!(replay.stored().await, recorded);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn an_empty_prompt_continues_the_saved_message_with_its_attachment() {
    let _reset = isolate();
    harn_clock::test_support::with_local_tasks(async {
        let mut served = Served::start().await;
        let blocks = serde_json::json!([
            {"type": "text", "text": "what is this?"},
            {"type": "image", "mimeType": "image/png", "data": "iVBORw0KGgo="},
        ]);
        let params = serde_json::json!({
            "sessionId": served.session_id, "messageId": "m1", "prompt": blocks,
        });
        let saved = served.send("session/save_prompt", params).await;
        assert_eq!(saved["result"]["saved"], true, "{saved}");
        let before = served.stored_contents().await;
        assert_eq!(before[0][1]["type"], "image", "{before:?}");

        let mut served = served.restart().await;
        let retry = serde_json::json!({
            "sessionId": served.session_id, "messageId": "m1", "prompt": [],
        });
        let answered = served.send("session/prompt", retry.clone()).await;
        assert_eq!(answered["result"]["stopReason"], "end_turn", "{answered}");
        assert_eq!(served.stored_contents().await, before);
        assert_eq!(served.replies().await, 1);

        // It has its reply now, so there is nothing left to continue.
        let refused = served.send("session/prompt", retry).await;
        let message = refused["error"]["message"].as_str().unwrap_or_default();
        assert!(message.contains("no unanswered message"), "{refused}");
        assert_eq!(served.replies().await, 1);
    })
    .await;
}

/// A client learns from Harn which prompt has no reply, and can remove only
/// that one, before and after a restart.
#[tokio::test(flavor = "current_thread")]
async fn only_an_unanswered_prompt_is_named_and_removed() {
    let _reset = isolate();
    harn_clock::test_support::with_local_tasks(async {
        let mut served = Served::start().await;
        let answered = served
            .prompt("answer me", serde_json::json!({"messageId": "m1"}))
            .await;
        assert_eq!(answered["result"]["stopReason"], "end_turn", "{answered}");
        assert!(served.unanswered().await.is_null());

        for (restart, id) in [(false, "m2"), (true, "m3")] {
            let params = serde_json::json!({"messageId": id});
            let saved = served
                .request("session/save_prompt", "one more", params)
                .await;
            assert_eq!(saved["result"]["saved"], true, "{saved}");
            if restart {
                served = served.restart().await;
            }
            assert_eq!(served.unanswered().await, id);

            let refused = served.take_back("m1").await;
            let message = refused["error"]["message"].as_str().unwrap_or_default();
            assert!(message.contains("no unanswered message"), "{refused}");
            assert_eq!(served.unanswered().await, id, "a refusal changes nothing");

            let removed = served.take_back(id).await;
            assert_eq!(removed["result"]["removedTurnCount"], 1, "{removed}");
            assert!(served.unanswered().await.is_null());
            served = served.restart().await;
            assert!(served.unanswered().await.is_null(), "gone from the store");
            assert_eq!(served.replies().await, 1);
        }
    })
    .await;
}

/// What the model says next, in order.
fn answer_with(replies: Vec<serde_json::Value>) {
    let replies = replies.into_iter().map(|mut reply| {
        reply["model"] = "served-proof".into();
        reply["provider"] = "mock".into();
        harn_vm::llm::parse_llm_mock_value(&reply).expect("mock reply")
    });
    harn_vm::llm::install_cli_llm_mocks(replies.collect());
}

/// A client sends a message anew by cutting the history back to before it. The
/// model then knows the message once and nothing that came after it.
#[tokio::test(flavor = "current_thread")]
async fn a_history_is_cut_before_any_message() {
    let _reset = isolate();
    harn_clock::test_support::with_local_tasks(async {
        for restart in [false, true] {
            answer_with(vec![serde_json::json!({"text": "all done"}); 4]);
            let mut served = Served::start().await;
            for (id, text) in [("m1", "apple"), ("m2", "banana"), ("m3", "cherry")] {
                let params = serde_json::json!({"messageId": id});
                let answered = served.prompt(text, params).await;
                assert_eq!(answered["result"]["stopReason"], "end_turn", "{answered}");
            }
            if restart {
                served = served.restart().await;
            }
            let refused = served.cut_before("unknown").await;
            let reason = refused["error"]["message"].as_str().unwrap_or_default();
            assert!(reason.contains("no message `unknown`"), "{refused}");

            // An answered message in the middle goes with everything behind it.
            let cut = served.cut_before("m2").await;
            assert!(
                cut["result"]["removedTurnCount"].as_u64() >= Some(4),
                "{cut}"
            );
            if restart {
                served = served.restart().await;
            }
            let given = served.given_for("banana", "m4").await;
            let times = ["apple", "banana", "cherry"].map(|word| given.matches(word).count());
            assert_eq!(times, [1, 1, 0], "{given}");

            // A turn that used a tool and then failed leaves half an answer.
            answer_with(vec![
                serde_json::json!({"text": "```tool\n{\"name\": \"inspect\", \"args\": {}}\n```"}),
                serde_json::json!({"error": {"category": "auth", "message": "refused"}}),
            ]);
            let params = serde_json::json!({"messageId": "m5"});
            let halfway = served.prompt("stop halfway", params).await;
            assert_eq!(served.replies().await, 5, "{halfway}");
            if restart {
                served = served.restart().await;
            }
            let refused = served.take_back("m5").await;
            assert!(
                refused["error"].is_object(),
                "it has part of a reply: {refused}"
            );
            let cut = served.cut_before("m5").await;
            assert!(
                cut["result"]["removedTurnCount"].as_u64() >= Some(2),
                "{cut}"
            );
            answer_with(vec![serde_json::json!({"text": "all done"})]);
            let given = served.given_for("go on", "m6").await;
            let times = ["banana", "stop halfway", "go on"].map(|word| given.matches(word).count());
            assert_eq!(times, [1, 0, 1], "{given}");
        }
    })
    .await;
}

/// A refused removal must not cost the turn that is running.
#[tokio::test(flavor = "current_thread")]
async fn a_removal_during_a_turn_is_refused_and_the_turn_finishes() {
    let _reset = isolate();
    harn_clock::test_support::with_local_tasks(async {
        let mut served = Served::start().await;
        let request = |id: u64, method: &str, mut params: serde_json::Value| {
            params["sessionId"] = served.session_id.clone().into();
            let message = serde_json::json!({
                "jsonrpc": "2.0", "id": id, "method": method, "params": params,
            });
            served.request_tx.send(message).expect("send request");
        };
        let prompt = [serde_json::json!({"type": "text", "text": "answer me"})];
        request(
            50,
            "session/prompt",
            serde_json::json!({"prompt": prompt, "messageId": "m1", "saveOnArrival": true}),
        );
        // The turn waits for this answer, so it is running until it gets one.
        let question = loop {
            let message = recv_json(&mut served.response_rx).await;
            if message["method"] == "host/capabilities" {
                break message;
            }
            assert_ne!(message["id"], 50, "the turn ended early: {message}");
        };
        for (id, place) in [(51, "messageId"), (52, "beforeMessageId")] {
            request(id, "session/truncate", serde_json::json!({place: "m1"}));
            let refused = loop {
                let message = recv_json(&mut served.response_rx).await;
                if message["id"] == id {
                    break message;
                }
            };
            let reason = refused["error"]["message"].as_str().unwrap_or_default();
            assert!(reason.contains("a turn is running"), "{refused}");
        }

        reply_empty_result(&served.request_tx, &question);
        let answered = loop {
            let message = recv_json(&mut served.response_rx).await;
            if message["method"] == "host/capabilities" {
                reply_empty_result(&served.request_tx, &message);
            } else if message["id"] == 50 {
                break message;
            }
        };
        assert_eq!(answered["result"]["stopReason"], "end_turn", "{answered}");
        assert_eq!(served.stored().await, ["answer me"]);
        assert_eq!(served.replies().await, 1);
    })
    .await;
}

/// File checkpoints refuse a message id they have seen. A retry carries one.
#[tokio::test(flavor = "current_thread")]
async fn a_failed_turn_is_tried_again_under_its_message_id() {
    let _reset = isolate();
    harn_clock::test_support::with_local_tasks(async {
        let dir = tempfile::tempdir().expect("project");
        let mut served = Served::start_in(dir, cfg!(feature = "hostlib")).await;
        let params = serde_json::json!({"messageId": "m1", "saveOnArrival": true});
        let failed = served.prompt("fail early", params).await;
        assert!(failed["error"].is_object(), "{failed}");

        let retry = serde_json::json!({
            "sessionId": served.session_id, "messageId": "m1", "prompt": [],
        });
        let again = served.send("session/prompt", retry).await;
        let message = again["error"]["message"].as_str().unwrap_or_default();
        assert!(message.contains("preparation failed"), "{again}");
        assert_eq!(served.stored().await, ["fail early"]);
    })
    .await;
}

/// However a prompt is saved ahead of its turn, the model is given what an
/// ordinary prompt would give it, and the store keeps the attachments.
#[tokio::test(flavor = "current_thread")]
async fn a_prompt_saved_ahead_reaches_the_model_like_an_ordinary_one() {
    let _reset = isolate();
    harn_clock::test_support::with_local_tasks(async {
        let text = serde_json::json!({"type": "text", "text": "typed words"});
        let image =
            serde_json::json!({"type": "image", "mimeType": "image/png", "data": "iVBORw0KGgo="});
        let note = serde_json::json!({"type": "resource", "resource": {
            "uri": "file:///note.txt", "mimeType": "text/plain", "text": "attached words",
        }});
        for blocks in [
            vec![text.clone()],
            vec![note.clone()],
            vec![image.clone()],
            vec![note.clone(), text.clone()],
            vec![note.clone(), image, text],
        ] {
            let (ordinary, _) = turn(&blocks, "ordinary").await;
            for way in ["on arrival", "by the host"] {
                let (given, stored) = turn(&blocks, way).await;
                assert_eq!(given, ordinary, "{way}: {blocks:?}");
                assert_eq!(stored.len(), 1, "{way}: {stored:?}");
                if blocks[0] == note {
                    assert_eq!(stored[0][0]["_harn"]["source_content"], note, "{way}");
                }
            }
        }
    })
    .await;
}

/// Answer `blocks` in a project of its own. Returns what the model was given
/// and the stored prompts. The project's path and the random value Harn puts
/// into its own messages differ between any two turns, so they are left out.
async fn turn(blocks: &[serde_json::Value], way: &str) -> (String, Vec<serde_json::Value>) {
    let mut served = Served::start().await;
    let mut params = serde_json::json!({"messageId": "m1", "prompt": blocks});
    if way == "on arrival" {
        params["saveOnArrival"] = true.into();
    }
    if way == "by the host" {
        // An earlier call has opened a session of this name.
        harn_vm::agent_sessions::reset_session_store();
        served.session_id = "chosen-by-the-host".to_string();
        let launcher = harn_vm::security::LauncherEnvironment::from_snapshot(Default::default());
        let scope =
            harn_vm::SessionStoreScope::resolve(served.dir.path(), &launcher).expect("store scope");
        let session = harn_vm::UnopenedSession::New("chosen-by-the-host");
        for newly_saved in [true, false] {
            let saved = harn_vm::save_prompt_unopened(&scope, session, "m1", blocks).await;
            assert_eq!(saved.expect("save").newly_saved, newly_saved);
        }
        served = served.restart().await;
        assert_eq!(served.unanswered().await, "m1");
        params["prompt"] = serde_json::json!([]);
    }
    std::fs::write(served.dir.path().join("show-request"), "").expect("marker");
    params["sessionId"] = served.session_id.clone().into();
    let answered = served.send("session/prompt", params).await;
    assert_eq!(answered["result"]["stopReason"], "end_turn", "{answered}");
    assert_eq!(served.replies().await, 1);
    let given = served.seen();
    assert_ne!(
        given,
        serde_json::json!([]),
        "the model was given the prompt"
    );
    let project = served.dir.path().to_string_lossy();
    let given = given.to_string().replace(project.as_ref(), "project");
    let mut parts = given.split(r#"nonce=\""#);
    let first = parts.next().unwrap_or_default().to_string();
    let given = parts.fold(first, |text, part| {
        text + part.trim_start_matches(|c: char| c != '\\')
    });
    (given, served.stored_contents().await)
}
