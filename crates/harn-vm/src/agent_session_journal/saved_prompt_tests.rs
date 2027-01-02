use serde_json::{json, Value};

use super::*;

mod cut_history;

const SESSION: &str = "saved-prompt";

struct Project {
    scope: crate::SessionStoreScope,
    _dir: tempfile::TempDir,
}

impl Project {
    fn new() -> Self {
        crate::agent_sessions::reset_session_store();
        crate::orchestration::clear_session_hooks();
        let dir = tempfile::tempdir().expect("project");
        let launcher = crate::security::LauncherEnvironment::from_snapshot(Default::default());
        let scope = crate::SessionStoreScope::resolve(dir.path(), &launcher).expect("store scope");
        crate::agent_sessions::open_or_create_for_test(Some(SESSION.to_string()));
        Self { scope, _dir: dir }
    }

    async fn save(&self, id: &str, text: &str) -> Result<PromptSave, VmError> {
        let content = json!(text);
        self.scope
            .run(save_prompt_on_arrival(SESSION, id, &content))
            .await
    }

    /// Start a run's journal and open it with `text`, as an agent loop does.
    async fn open_run(&self, id: &str, text: &str) {
        self.start_journal().await;
        let message = json!({"role": "user", "content": text, "messageId": id});
        open_run(SESSION, message).await.expect("open run");
        flush(SESSION).await.expect("flush run");
    }

    async fn start_journal(&self) {
        let prepared = self
            .scope
            .run(prepare(
                SESSION,
                &DictMap::new(),
                "run".to_string(),
                "turn".to_string(),
            ))
            .await
            .expect("prepare run");
        crate::agent_sessions::install_journal(SESSION, prepared.state).expect("install journal");
    }

    /// Drop the live session and load it from the store, as `session/load` does.
    async fn restart(&self) {
        crate::agent_sessions::reset_session_store();
        crate::agent_sessions::open_or_create_for_test(Some(SESSION.to_string()));
        let history = hydrate_events(self.rows().await);
        history.restore(SESSION).expect("reload session");
    }

    fn store(&self) -> crate::stdlib::canonical_store::CanonicalStore {
        let _scope = self.scope.enter();
        crate::open_canonical_store(self.scope.workspace()).expect("store")
    }

    async fn rows(&self) -> Vec<harn_session_store::StoredEvent> {
        self.store().read_all(SESSION).await.expect("read events")
    }

    async fn truncate(&self, keep: usize) {
        let dir = {
            let _scope = self.scope.enter();
            session_store::canonical_store_state_dir(None).unwrap()
        };
        crate::agent_sessions::truncate_canonical(&self.store(), dir.as_path(), SESSION, keep)
            .await
            .unwrap();
    }

    async fn save_only(&self, id: &str, text: &str) -> Result<PromptSave, VmError> {
        let content = json!(text);
        self.scope.run(save_prompt(SESSION, id, &content)).await
    }

    async fn message_rows(&self) -> usize {
        let rows = self.rows().await;
        rows.iter()
            .filter(|row| row.kind == SessionEventKind::Message)
            .count()
    }

    async fn texts(&self) -> Vec<String> {
        texts(&hydrate_events(self.rows().await).messages)
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        crate::agent_sessions::reset_session_store();
        crate::orchestration::clear_session_hooks();
    }
}

fn inject(message: Value) {
    crate::agent_sessions::inject_message(SESSION, crate::json_to_vm_value(&message))
        .expect("inject message");
}

fn inject_opening(id: &str, text: &str) {
    let message = json!({"role": "user", "content": text, "messageId": id});
    crate::agent_sessions::inject_opening_message(SESSION, crate::json_to_vm_value(&message))
        .expect("inject opening message");
}

fn texts(messages: &[Value]) -> Vec<String> {
    messages
        .iter()
        .map(|message| message["content"].as_str().unwrap_or_default().to_string())
        .collect()
}

fn live_texts() -> Vec<String> {
    let transcript = crate::agent_sessions::transcript(SESSION).expect("live transcript");
    let transcript = crate::llm::helpers::vm_value_to_json(&transcript);
    texts(transcript["messages"].as_array().expect("messages"))
}

#[tokio::test(flavor = "current_thread")]
async fn a_saved_prompt_stays_one_message_when_its_run_opens() {
    let project = Project::new();
    assert_eq!(
        project.save("m1", "hello").await.unwrap(),
        PromptSave::Saved
    );
    assert_eq!(project.texts().await, ["hello"], "saved before any run");
    assert!(live_texts().is_empty(), "the run has not opened yet");

    project.open_run("m1", "hello").await;

    assert_eq!(project.message_rows().await, 1);
    assert_eq!(live_texts(), ["hello"]);
}

#[tokio::test(flavor = "current_thread")]
async fn opening_with_text_blocks_keeps_the_saved_text() {
    let project = Project::new();
    project.save("m1", "hello").await.unwrap();
    project.start_journal().await;
    let blocks = json!([{"type": "text", "text": "hello"}]);
    let message = json!({"role": "user", "content": blocks, "messageId": "m1"});
    crate::agent_sessions::inject_opening_message(SESSION, crate::json_to_vm_value(&message))
        .unwrap();
    flush(SESSION).await.unwrap();

    assert_eq!(project.message_rows().await, 1);
    assert_eq!(project.texts().await, ["hello"]);
}

#[tokio::test(flavor = "current_thread")]
async fn a_changed_opening_message_replaces_the_saved_one() {
    let project = Project::new();
    project.save("m1", "hello").await.unwrap();
    project.open_run("m1", "hello, with a file").await;
    assert_eq!(project.texts().await, ["hello, with a file"]);
    assert_eq!(live_texts(), ["hello, with a file"]);
}

#[tokio::test(flavor = "current_thread")]
async fn a_saved_prompt_is_never_replaced_once_a_message_follows_it() {
    let project = Project::new();
    project.save("m1", "hello").await.unwrap();
    project.start_journal().await;
    inject(json!({"role": "assistant", "content": "already answering"}));
    inject_opening("m1", "something else");
    flush(SESSION).await.unwrap();
    assert_eq!(project.texts().await, ["hello", "already answering"]);
    assert_eq!(live_texts(), ["something else", "already answering"]);
}

#[tokio::test(flavor = "current_thread")]
async fn a_message_with_another_id_leaves_the_saved_prompt_alone() {
    let project = Project::new();
    project.save("m1", "hello").await.unwrap();
    project.open_run("m2", "another task").await;
    inject(json!({"role": "assistant", "content": "the reply"}));
    flush(SESSION).await.unwrap();

    crate::agent_sessions::settle_saved_prompt(SESSION).unwrap();

    assert_eq!(
        project.texts().await,
        ["hello", "another task", "the reply"]
    );
    assert_eq!(
        live_texts(),
        project.texts().await,
        "a reload changes nothing"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn the_same_prompt_after_a_restart_is_still_one_message() {
    let project = Project::new();
    project.save("m1", "hello").await.unwrap();
    project.restart().await;
    assert_eq!(live_texts(), ["hello"], "a reopened session shows it");

    let again = project.save("m1", "hello").await.unwrap();
    assert_eq!(again, PromptSave::AlreadySaved);
    project.open_run("m1", "hello").await;

    assert_eq!(project.message_rows().await, 1);
    assert_eq!(live_texts(), ["hello"]);
}

#[tokio::test(flavor = "current_thread")]
async fn an_answered_prompt_is_not_taken_up_again() {
    let project = Project::new();
    project.save("m1", "hello").await.unwrap();
    project.open_run("m1", "hello").await;
    inject(json!({"role": "assistant", "content": "the reply"}));
    flush(SESSION).await.unwrap();
    project.restart().await;

    let error = project.save("m1", "changed").await.unwrap_err().to_string();
    assert!(error.contains("earlier history"), "{error}");
    assert_eq!(project.texts().await, ["hello", "the reply"]);
}

#[tokio::test(flavor = "current_thread")]
async fn a_second_writer_cannot_save_at_the_same_time() {
    let project = Project::new();
    project.save("m1", "hello").await.unwrap();
    project.restart().await;
    let dir = {
        let _scope = project.scope.enter();
        session_store::canonical_store_state_dir(None).unwrap()
    };
    let other = SessionWriteLease::try_acquire(dir.as_path(), SESSION).expect("other writer");
    assert!(project.save("m1", "hello").await.is_err());
    drop(other);
    assert_eq!(project.message_rows().await, 1);
    assert_eq!(
        project.save("m1", "hello").await.unwrap(),
        PromptSave::AlreadySaved
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_deleted_session_is_not_created_again() {
    let project = Project::new();
    project.save("m1", "hello").await.unwrap();
    project.restart().await;
    project.store().hard_delete(SESSION).await.expect("delete");

    let saved = project.save("m2", "still there?").await.unwrap();

    assert_eq!(saved, PromptSave::Left("the session was deleted"));
    assert!(matches!(
        project.store().describe(SESSION).await,
        Err(harn_session_store::StoreError::NotFound(_))
    ));
}

#[tokio::test(flavor = "current_thread")]
async fn a_prompt_whose_turn_never_opened_stays_in_the_live_history() {
    let project = Project::new();
    project.save("m1", "stopped early").await.unwrap();
    crate::agent_sessions::settle_saved_prompt(SESSION).unwrap();
    assert_eq!(live_texts(), ["stopped early"]);

    project.save("m2", "next").await.unwrap();
    project.open_run("m2", "next").await;
    assert_eq!(project.texts().await, ["stopped early", "next"]);
    assert_eq!(live_texts(), ["stopped early", "next"]);
}

#[tokio::test(flavor = "current_thread")]
async fn a_history_replaced_before_the_run_opens_keeps_the_prompt() {
    let project = Project::new();
    project.save("m1", "hello").await.unwrap();
    project.start_journal().await;
    let summary = json!({"role": "user", "content": "summary of earlier work"});
    crate::agent_sessions::replace_messages_with_summary(SESSION, &[summary], None).unwrap();
    inject_opening("m1", "hello");
    flush(SESSION).await.unwrap();
    assert_eq!(project.texts().await, ["summary of earlier work", "hello"]);
}

#[tokio::test(flavor = "current_thread")]
async fn a_history_trimmed_before_the_run_opens_takes_the_prompt_once() {
    for text in ["hello", "changed"] {
        let project = Project::new();
        project.save("m0", "earlier").await.unwrap();
        project.open_run("m0", "earlier").await;
        inject(json!({"role": "assistant", "content": "the reply"}));
        flush(SESSION).await.unwrap();
        project.restart().await;
        project.save("m1", "hello").await.unwrap();
        project.restart().await;
        let again = project.save("m1", "hello").await.unwrap();
        assert_eq!(again, PromptSave::AlreadySaved);
        crate::agent_sessions::trim(SESSION, 1).unwrap();

        project.open_run("m1", text).await;

        assert_eq!(live_texts(), ["the reply", text]);
        assert_eq!(project.texts().await, ["earlier", "the reply", text]);
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_message_taken_back_no_longer_follows_the_prompt() {
    let project = Project::new();
    project.save("m1", "hello").await.unwrap();
    project.start_journal().await;
    inject(json!({"role": "assistant", "content": "refused"}));
    assert!(crate::agent_sessions::pop_last_if_assistant(SESSION).unwrap());

    inject_opening("m1", "changed");
    flush(SESSION).await.unwrap();

    assert_eq!(live_texts(), ["changed"]);
    assert_eq!(project.texts().await, ["changed"]);
}

#[tokio::test(flavor = "current_thread")]
async fn a_stored_history_truncated_before_the_run_opens_keeps_the_prompt_once() {
    for keep in [0, 1] {
        let project = Project::new();
        project.save("m1", "hello").await.unwrap();
        project.truncate(keep).await;

        project.open_run("m1", "hello").await;

        assert_eq!(live_texts(), ["hello"], "keep {keep}");
        assert_eq!(project.texts().await, ["hello"], "keep {keep}");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn truncating_only_what_follows_a_saved_prompt_keeps_it_once() {
    let project = Project::new();
    project.save("m1", "hello").await.unwrap();
    project.start_journal().await;
    inject(json!({"role": "user", "content": "a follower"}));
    flush(SESSION).await.unwrap();
    crate::agent_sessions::clear_journal(SESSION);
    assert_eq!(project.texts().await, ["hello", "a follower"]);

    project.truncate(1).await;
    project.open_run("m1", "hello").await;

    assert_eq!(live_texts(), ["hello"]);
    assert_eq!(project.texts().await, ["hello"]);
}

#[tokio::test(flavor = "current_thread")]
async fn saving_alone_twice_changes_nothing_and_other_content_is_refused() {
    let project = Project::new();
    for restart in [false, true] {
        if restart {
            project.restart().await;
        }
        let first = project.save_only("m1", "hello").await.unwrap();
        let expected = if restart {
            PromptSave::AlreadySaved
        } else {
            PromptSave::Saved
        };
        assert_eq!(first, expected);
        let error = project.save_only("m1", "other").await.unwrap_err();
        assert!(error.to_string().contains("other content"), "{error}");
        let again = project.save_only("m1", "hello").await.unwrap();
        assert_eq!(again, PromptSave::AlreadySaved);
        assert_eq!(project.texts().await, ["hello"], "restart {restart}");
    }
    project.open_run("m1", "hello").await;
    assert_eq!(project.texts().await, ["hello"]);
    assert_eq!(live_texts(), ["hello"]);
}

#[tokio::test(flavor = "current_thread")]
async fn a_prompt_with_a_masked_secret_can_be_saved_again_after_a_restart() {
    let project = Project::new();
    let text = format!("use {}{}", "ghp_", "a1B2".repeat(9));
    project.save_only("m1", &text).await.unwrap();
    project.restart().await;
    assert_ne!(project.texts().await, [text.as_str()], "the store masks it");

    let again = project.save_only("m1", &text).await.unwrap();

    assert_eq!(again, PromptSave::AlreadySaved);
    assert_eq!(project.message_rows().await, 1);
}

#[tokio::test(flavor = "current_thread")]
async fn nothing_is_saved_alone_while_a_turn_runs() {
    let project = Project::new();
    project.open_run("m1", "hello").await;

    let saved = project.save_only("m2", "slipped in").await.unwrap();

    assert_eq!(saved, PromptSave::Left("a turn is running"));
    assert_eq!(project.texts().await, ["hello"]);
    assert_eq!(live_texts(), ["hello"]);
}

#[tokio::test(flavor = "current_thread")]
async fn a_prompt_whose_turn_never_came_stays_ahead_of_the_next() {
    let project = Project::new();
    project.save_only("m1", "never answered").await.unwrap();
    project.save_only("m2", "next").await.unwrap();
    project.open_run("m2", "next").await;
    assert_eq!(project.texts().await, ["never answered", "next"]);
    assert_eq!(live_texts(), ["never answered", "next"]);
}

#[tokio::test(flavor = "current_thread")]
async fn other_content_under_the_id_of_an_unanswered_prompt_is_its_own_message() {
    let project = Project::new();
    project.open_run("m1", "hello").await;
    project.restart().await;
    project.open_run("m1", "something else").await;
    assert_eq!(project.texts().await, ["hello", "something else"]);
    assert_eq!(live_texts(), ["hello", "something else"]);
}

#[tokio::test(flavor = "current_thread")]
async fn a_prompt_followed_only_by_the_runs_own_hints_is_still_unanswered() {
    #[derive(Debug)]
    enum Again {
        Saved,
        Continued,
        Sent,
    }
    for again in [Again::Saved, Again::Continued, Again::Sent] {
        let project = Project::new();
        project.save("m1", "hello").await.unwrap();
        project.open_run("m1", "hello").await;
        // As the run adds it, so a change of its role shows here.
        inject(crate::llm::helpers::tracked_directive_envelope_message(
            "r1", "a hint",
        ));
        flush(SESSION).await.unwrap();
        let before = project.texts().await;
        assert_eq!(before.len(), 2);
        project.restart().await;

        match again {
            Again::Saved => {
                let saved = project.save_only("m1", "hello").await.unwrap();
                assert_eq!(saved, PromptSave::AlreadySaved);
            }
            Again::Continued => {
                let continued = continue_saved_prompt(SESSION, "m1");
                let content = project.scope.run(continued).await.unwrap();
                assert_eq!(content, json!("hello"));
            }
            Again::Sent => {}
        }
        project.open_run("m1", "hello").await;

        assert_eq!(project.texts().await, before, "{again:?}");
        assert_eq!(live_texts(), before, "{again:?}");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn truncating_to_the_index_of_a_saved_prompt_takes_it_back() {
    let project = Project::new();
    project.open_run("m1", "hello").await;
    inject(json!({"role": "assistant", "content": "the reply"}));
    flush(SESSION).await.unwrap();
    crate::agent_sessions::clear_journal(SESSION);
    project.save_only("m2", "taken back").await.unwrap();
    assert_eq!(project.texts().await, ["hello", "the reply", "taken back"]);

    let index = crate::agent_sessions::saved_prompt_index(SESSION).expect("held prompt");
    project.truncate(index).await;
    assert_eq!(project.texts().await, ["hello", "the reply"]);

    project.open_run("m3", "the changed version").await;
    let expected = ["hello", "the reply", "the changed version"];
    assert_eq!(project.texts().await, expected);
    assert_eq!(live_texts(), expected);
}

/// A project whose session no process has open.
async fn unopened() -> Project {
    let project = Project::new();
    crate::agent_sessions::reset_session_store();
    project
}

impl Project {
    async fn save_unopened(
        &self,
        session: UnopenedSession<'_>,
        id: &str,
        prompt: Value,
    ) -> Result<WaitingPrompt, VmError> {
        let blocks = prompt.as_array().expect("content blocks");
        save_prompt_unopened(&self.scope, session, id, blocks).await
    }
}

fn words(text: &str) -> Value {
    json!([{"type": "text", "text": text}])
}

#[tokio::test(flavor = "current_thread")]
async fn a_prompt_saved_to_an_unopened_session_is_one_message_when_its_run_opens() {
    let project = unopened().await;
    let new = UnopenedSession::New(SESSION);

    let first = project.save_unopened(new, "m1", words("hello")).await;
    let again = project.save_unopened(new, "m1", words("hello")).await;
    let (first, again) = (first.unwrap(), again.unwrap());
    assert!(first.newly_saved && !again.newly_saved);
    assert_eq!(first.source_event_id, again.source_event_id);
    let rows = project.rows().await;
    let row = rows
        .iter()
        .find(|row| row.kind == SessionEventKind::Message);
    let named = row.and_then(|row| row.headers.get("source_event_id"));
    assert_eq!(named, Some(&first.source_event_id));
    let error = project.save_unopened(new, "m1", words("other")).await;
    let error = error.unwrap_err().to_string();
    assert!(error.contains("other content"), "{error}");
    assert_eq!(project.texts().await, ["hello"]);
    assert!(
        crate::agent_sessions::transcript(SESSION).is_none(),
        "saving opens no session"
    );

    project.restart().await;
    project.open_run("m1", "hello").await;
    assert_eq!(project.message_rows().await, 1);
    assert_eq!(live_texts(), ["hello"]);
}

#[tokio::test(flavor = "current_thread")]
async fn an_unopened_session_in_use_refuses_at_once() {
    let project = unopened().await;
    let new = UnopenedSession::New(SESSION);
    project
        .save_unopened(new, "m1", words("hello"))
        .await
        .unwrap();
    let dir = {
        let _scope = project.scope.enter();
        session_store::canonical_store_state_dir(None).unwrap()
    };
    let other = SessionWriteLease::try_acquire(dir.as_path(), SESSION).expect("other writer");

    let error = project.save_unopened(new, "m2", words("next")).await;
    let category = crate::value::error_to_category(&error.unwrap_err());
    assert_eq!(category, crate::value::ErrorCategory::ResourceBusy);
    assert_eq!(project.texts().await, ["hello"]);

    drop(other);
    project
        .save_unopened(new, "m2", words("next"))
        .await
        .unwrap();
    assert_eq!(project.texts().await, ["hello", "next"]);
}

#[tokio::test(flavor = "current_thread")]
async fn an_open_session_is_not_saved_to_behind_its_back() {
    let project = Project::new();
    let new = UnopenedSession::New(SESSION);
    let refused = project.save_unopened(new, "m1", words("hello")).await;
    let error = refused.unwrap_err().to_string();
    assert!(error.contains("is open in this process"), "{error}");
}

#[tokio::test(flavor = "current_thread")]
async fn a_deleted_unopened_session_is_not_created_again() {
    let project = unopened().await;
    let new = UnopenedSession::New(SESSION);
    project
        .save_unopened(new, "m1", words("hello"))
        .await
        .unwrap();
    project.store().hard_delete(SESSION).await.expect("delete");

    let stored = UnopenedSession::Stored(SESSION);
    let saved = project
        .save_unopened(stored, "m2", words("still there?"))
        .await;

    let error = saved.unwrap_err().to_string();
    assert!(error.contains("the session was deleted"), "{error}");
    assert!(matches!(
        project.store().describe(SESSION).await,
        Err(harn_session_store::StoreError::NotFound(_))
    ));
}
