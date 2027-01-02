//! A chat that was cut back shows only what remains when it is opened again,
//! through every reader, while the cut rows stay in the store.

use super::*;
use crate::agent_events::AgentEvent;
use crate::agent_session_restore::load_canonical_session_replay_from_store;
use crate::session_recap::{query_session_recap, SessionRecapQuery};
use crate::session_timeline::{query_session_store_timeline, SessionTimelineQuery};

/// Answer `text` with one tool step and a reply.
async fn turn(project: &Project, text: &str) {
    project.start_journal().await;
    let call = format!("call-{text}");
    inject(json!({"role": "user", "content": text, "messageId": format!("id-{text}")}));
    inject(json!({"role": "assistant", "content": "", "tool_calls": [
        {"id": call, "name": "look", "arguments": {}},
    ]}));
    inject(json!({"role": "tool", "tool_call_id": call, "name": "look", "content": "seen"}));
    inject(json!({"role": "assistant", "content": format!("re {text}")}));
    end_run(project).await;
}

/// Store the run's rows and let go of the chat.
async fn end_run(project: &Project) {
    flush(SESSION).await.expect("flush run");
    project.restart().await;
}

/// What a person sees after opening the chat again: messages by their text, a
/// tool step by its call. The readers must agree.
async fn reopened(project: &Project) -> Vec<String> {
    project.restart().await;
    let store = project.store();
    let replay = project
        .scope
        .run(load_canonical_session_replay_from_store(&store, SESSION))
        .await
        .expect("replay")
        .expect("the store knows the session");
    let replayed: Vec<String> = replay
        .events
        .iter()
        .filter_map(|replayed| match &replayed.event {
            AgentEvent::UserMessage { content, .. } => {
                Some(content[0]["text"].as_str().expect("text").to_string())
            }
            AgentEvent::AgentMessageChunk { content, .. } => Some(content.clone()),
            AgentEvent::ToolCall { tool_call_id, .. } => Some(tool_call_id.clone()),
            _ => None,
        })
        .collect();

    let timeline = query_session_store_timeline(&store, SessionTimelineQuery::for_session(SESSION))
        .await
        .expect("timeline")
        .expect("the store knows the session");
    let listed = serde_json::to_string(&timeline.nodes).expect("nodes");
    let recap = query_session_recap(
        &store,
        SessionRecapQuery {
            session_id: SESSION.to_string(),
            ..SessionRecapQuery::default()
        },
    )
    .await
    .expect("recap")
    .expect("the store knows the session");
    let recap = serde_json::to_string(&recap.turns).expect("turns");
    let places = store.history_boundaries(SESSION).await.expect("places");
    for row in project.rows().await {
        let Some(source) = row.headers.get("source_event_id") else {
            continue;
        };
        let text = row.payload["raw_message"]["content"].as_str().unwrap_or("");
        if row.kind != SessionEventKind::Message || text.is_empty() {
            continue;
        }
        let shown = replayed.iter().any(|seen| seen == text);
        assert_eq!(
            listed.contains(&format!("\"{text}\"")),
            shown,
            "timeline: {text}"
        );
        assert_eq!(
            recap.contains(&format!("\"{text}\"")),
            shown,
            "recap: {text}"
        );
        let place = places
            .positions
            .iter()
            .any(|place| &place.source_event_id == source);
        assert_eq!(place, shown, "a place to return to: {text}");
    }
    replayed
}

fn steps(words: &[&str]) -> Vec<String> {
    words
        .iter()
        .flat_map(|word| {
            [
                word.to_string(),
                format!("call-{word}"),
                format!("re {word}"),
            ]
        })
        .collect()
}

#[tokio::test(flavor = "current_thread")]
async fn a_reopened_chat_shows_only_what_cuts_left() {
    let project = Project::new();
    for word in ["ant", "bee", "cat"] {
        turn(&project, word).await;
    }
    assert_eq!(reopened(&project).await, steps(&["ant", "bee", "cat"]));
    let rows = project.message_rows().await;

    project.truncate(8).await;
    assert_eq!(reopened(&project).await, steps(&["ant", "bee"]));
    assert_eq!(project.message_rows().await, rows, "the rows stay stored");

    // A second cut further back, and then a turn that stays.
    turn(&project, "dog").await;
    assert_eq!(reopened(&project).await, steps(&["ant", "bee", "dog"]));
    project.truncate(4).await;
    turn(&project, "elk").await;
    assert_eq!(reopened(&project).await, steps(&["ant", "elk"]));

    project.truncate(0).await;
    assert!(reopened(&project).await.is_empty());
}

/// A turn that stopped halfway goes as a whole, with the step it left open.
#[tokio::test(flavor = "current_thread")]
async fn half_an_answer_does_not_come_back() {
    let project = Project::new();
    turn(&project, "ant").await;
    project.start_journal().await;
    inject(json!({"role": "user", "content": "bee", "messageId": "id-bee"}));
    inject(json!({"role": "assistant", "content": "", "tool_calls": [
        {"id": "call-bee", "name": "look", "arguments": {}},
    ]}));
    end_run(&project).await;
    project.truncate(4).await;
    turn(&project, "cat").await;
    assert_eq!(reopened(&project).await, steps(&["ant", "cat"]));
}

/// Messages a summary stands for left the model's history, not the chat.
#[tokio::test(flavor = "current_thread")]
async fn a_summary_hides_nothing_before_or_after_a_cut() {
    let project = Project::new();
    turn(&project, "ant").await;
    turn(&project, "bee").await;
    summarize(&project).await;
    turn(&project, "cat").await;
    assert_eq!(reopened(&project).await, steps(&["ant", "bee", "cat"]));

    let kept = project.texts().await.len() - 4;
    project.truncate(kept).await;
    assert_eq!(reopened(&project).await, steps(&["ant", "bee"]));

    turn(&project, "dog").await;
    summarize(&project).await;
    assert_eq!(reopened(&project).await, steps(&["ant", "bee", "dog"]));
}

async fn summarize(project: &Project) {
    project.start_journal().await;
    let summary = "what happened so far";
    let messages = [json!({"role": "user", "content": summary})];
    crate::agent_sessions::replace_messages_with_summary(SESSION, &messages, Some(summary))
        .expect("summarize");
    end_run(project).await;
}

/// A cut takes the conversation back, not what was decided about the chat.
#[tokio::test(flavor = "current_thread")]
async fn a_goal_and_a_title_set_in_a_removed_turn_still_hold() {
    use crate::agent_sessions::{session_goal, set_session_goal, SessionGoalMetadata};
    let project = Project::new();
    turn(&project, "ant").await;
    project.start_journal().await;
    inject(json!({"role": "user", "content": "bee", "messageId": "id-bee"}));
    let goal = crate::llm::helpers::GoalPinSpec {
        objective: "Ship it".to_string(),
        success_criteria: Vec::new(),
        retired_criteria: Vec::new(),
        constraints: Vec::new(),
        budget: serde_json::Map::new(),
    };
    set_session_goal(SESSION, goal.clone(), SessionGoalMetadata::default()).expect("set goal");
    end_run(&project).await;
    let title = harn_session_store::UpdateSession {
        title: Some("Insects".to_string()),
        title_pinned: Some(true),
        ..Default::default()
    };
    let store = project.store();
    store.update(SESSION, title).await.expect("rename");

    project.truncate(4).await;
    assert_eq!(reopened(&project).await, steps(&["ant"]));
    let loaded = project
        .scope
        .run(load_canonical_session_replay_from_store(&store, SESSION))
        .await
        .expect("replay")
        .expect("the store knows the session");
    crate::agent_sessions::reset_session_store();
    crate::agent_sessions::open_or_create_for_test(Some(SESSION.to_string()));
    loaded.restore_transcript(SESSION).expect("load");
    assert_eq!(session_goal(SESSION).expect("goal").spec, Some(goal));
    let meta = store.describe(SESSION).await.expect("session");
    assert_eq!(meta.title.as_deref(), Some("Insects"));
}

/// Save `id` as `saved` and answer it, with the turn opening as `opened`.
async fn answer_changed(project: &Project, id: &str, saved: &str, opened: &str) {
    project.save(id, saved).await.expect("save");
    project.open_run(id, opened).await;
    inject(json!({"role": "assistant", "content": format!("re {opened}")}));
    end_run(project).await;
}

/// The row a turn replaced is gone for every reader, also around a cut.
#[tokio::test(flavor = "current_thread")]
async fn a_replaced_message_appears_once_in_its_place() {
    let project = Project::new();
    turn(&project, "ant").await;
    answer_changed(&project, "m1", "bee", "bee and a note").await;
    turn(&project, "cat").await;
    let mut chat = steps(&["ant"]);
    chat.extend(["bee and a note", "re bee and a note"].map(String::from));
    let before_cat = chat.clone();
    chat.extend(steps(&["cat"]));
    assert_eq!(reopened(&project).await, chat);
    let rows = project.rows().await;
    assert!(
        rows.iter()
            .any(|row| row.payload["raw_message"]["content"] == "bee"),
        "the old row stays stored"
    );

    project.truncate(6).await;
    assert_eq!(reopened(&project).await, before_cat);
    project.truncate(4).await;
    assert_eq!(reopened(&project).await, steps(&["ant"]));
}

#[tokio::test(flavor = "current_thread")]
async fn a_refused_prompt_does_not_come_back() {
    let project = Project::new();
    turn(&project, "ant").await;
    project.save("m1", "bee").await.expect("save");
    project.start_journal().await;
    crate::agent_sessions::withdraw_saved_prompt(SESSION);
    end_run(&project).await;
    turn(&project, "cat").await;
    assert_eq!(reopened(&project).await, steps(&["ant", "cat"]));
}

/// A step judge withdraws an answer that a person may have watched arrive.
#[tokio::test(flavor = "current_thread")]
async fn a_withdrawn_answer_stays_in_the_chat() {
    let project = Project::new();
    project.open_run("m1", "ant").await;
    inject(json!({"role": "assistant", "content": "re ant"}));
    flush(SESSION).await.expect("flush answer");
    assert!(crate::agent_sessions::pop_last_if_assistant(SESSION).expect("withdraw"));
    end_run(&project).await;
    assert_eq!(project.texts().await, ["ant"]);
    assert_eq!(reopened(&project).await, ["ant", "re ant"]);
}
