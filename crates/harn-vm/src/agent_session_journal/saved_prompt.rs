//! A user prompt written to the canonical store when it arrives, ahead of the
//! run that answers it. The run's agent loop recognizes the prompt by its
//! caller message id and continues that row instead of appending another.

use harn_session_store::{
    ReadRange, SessionMeta, SessionStatus, SessionStore, SessionType, SessionWriteLease,
};

use super::{append_event_for_payload, CanonicalStoreDir, JournalConfig};
use crate::agent_sessions::session_event::{SessionEventPayload, TranscriptRecord};
use crate::llm::helpers::{transcript_event_from_message, vm_value_to_json};
use crate::stdlib::canonical_store::CanonicalStore;
use crate::stdlib::{json_to_vm_value, session_store};
use crate::value::VmError;

/// How many of the newest events a repeated prompt is searched in. A prompt
/// that still waits for its reply is followed only by its run's bookkeeping.
const TAIL_EVENTS: u64 = 256;

/// The stored prompt a session's next agent loop opens with.
#[derive(Clone, Debug)]
pub(crate) struct SavedPrompt {
    pub message_id: String,
    pub source_event_id: String,
    pub event_id: u64,
    pub message: serde_json::Value,
    /// Run and turn the row was written under, for the run to adopt. A row
    /// from an earlier process keeps the identity of the run it belonged to.
    pub run: Option<(String, String)>,
    pub state_dir: CanonicalStoreDir,
    /// Whether the session held messages before this prompt, set when the
    /// session takes it.
    pub has_history: bool,
    /// Messages added to the live transcript since. They tell the prompt's
    /// place from the end, which stays right when earlier messages are dropped.
    pub followers: usize,
}

/// What became of a request to save a prompt on arrival.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptSave {
    /// The prompt is in the store.
    Saved,
    /// The store already held this prompt, still waiting for its reply.
    AlreadySaved,
    /// The agent loop saves it instead, for this reason.
    Left(&'static str),
}

/// Write a user prompt to the session's canonical store before any of its
/// turn runs. The caller vouches that nothing of its own may still refuse the
/// prompt. A session whose history was deleted is not created again, and a
/// registered `user_prompt_submit` hook still decides before anything is
/// written.
pub async fn save_prompt_on_arrival(
    session_id: &str,
    message_id: &str,
    content: &serde_json::Value,
) -> Result<PromptSave, VmError> {
    if crate::orchestration::has_user_prompt_hook() {
        return Ok(PromptSave::Left("a prompt hook decides first"));
    }
    if crate::agent_sessions::held_prompt_says(session_id, message_id, content).is_some() {
        return Ok(PromptSave::AlreadySaved);
    }
    let Some(facts) = crate::agent_sessions::prompt_save_facts(session_id) else {
        return Ok(PromptSave::Left("the session is busy or not open"));
    };
    let state_dir = match facts.known_store.clone() {
        Some(dir) => dir,
        None => session_store::canonical_store_state_dir(None)?,
    };
    // Held from the existence check to the append, so a deletion cannot fall
    // between them and be undone.
    let _lease = SessionWriteLease::try_acquire(state_dir.as_path(), session_id)
        .map_err(|error| session_store::session_lease_error("save prompt", error))?;
    let existing = session_store::describe_closed_checkpoint(&state_dir, session_id).await?;
    match &existing {
        Some(meta) => {
            if matches!(
                meta.status,
                SessionStatus::SoftDeleted | SessionStatus::HardDeleted
            ) {
                return Ok(PromptSave::Left("the session was deleted"));
            }
            crate::agent_sessions::validate_continuation_checkpoint(session_id, meta)
                .map_err(VmError::Runtime)?;
        }
        None if facts.known_store.is_some() || facts.messages > 0 => {
            return Ok(PromptSave::Left("the session was deleted"));
        }
        None => {}
    }
    let store = session_store::open_canonical_agent_session(
        &state_dir,
        session_id,
        facts.parent_id,
        SessionType::User,
    )
    .await?;
    if let Some(meta) = &existing {
        match find_waiting(&store, session_id, message_id, meta).await? {
            Waiting::Unanswered(saved) => {
                hold_again(session_id, message_id, saved, state_dir)?;
                return Ok(PromptSave::AlreadySaved);
            }
            Waiting::Answered => {
                return Err(VmError::Runtime(format!(
                    "message `{message_id}` is already part of the session's earlier history"
                )));
            }
            Waiting::Absent => {}
        }
    }

    let message = json_to_vm_value(&serde_json::json!({
        "role": "user", "content": content, "messageId": message_id,
    }));
    let transcript_event = vm_value_to_json(&transcript_event_from_message(&message));
    let message = vm_value_to_json(&message);
    let source_event_id = transcript_event["id"]
        .as_str()
        .ok_or_else(|| VmError::Runtime("saved prompt has no source identity".into()))?
        .to_string();
    let config = JournalConfig {
        store: store.clone(),
        run_id: format!("agent_run_{}", uuid::Uuid::now_v7()),
        turn_id: format!("agent_loop_{}", uuid::Uuid::now_v7()),
        workflow_learning_eligibility: super::WORKFLOW_LEARNING_EXCLUDED.to_string(),
    };
    let event = append_event_for_payload(
        &config,
        SessionEventPayload::Transcript(TranscriptRecord::new(
            transcript_event,
            Some(message.clone()),
        )),
    )?;
    let stored = store
        .append_batch(session_id, vec![event])
        .await
        .map_err(save_error)?;
    let event_id = stored
        .first()
        .map(|event| event.event_id)
        .ok_or_else(|| VmError::Runtime("saved prompt has no stored event".into()))?;
    let meta = store.describe(session_id).await.map_err(save_error)?;
    crate::agent_sessions::hold_saved_prompt(
        session_id,
        SavedPrompt {
            message_id: message_id.to_string(),
            source_event_id,
            event_id,
            message,
            run: Some((config.run_id, config.turn_id)),
            state_dir,
            has_history: false,
            followers: 0,
        },
        Some(&meta),
    )
    .map_err(VmError::Runtime)?;
    Ok(PromptSave::Saved)
}

/// Save a prompt and start nothing. The turn that later opens with `message_id`
/// continues it. A prompt saved before whose turn never came stays in the
/// history, ahead of this one. The same id with other content is refused.
pub async fn save_prompt(
    session_id: &str,
    message_id: &str,
    content: &serde_json::Value,
) -> Result<PromptSave, VmError> {
    use crate::agent_sessions::{held_prompt_says, journal_store, settle_saved_prompt};
    if journal_store(session_id).is_some() {
        return Ok(PromptSave::Left("a turn is running"));
    }
    if held_prompt_says(session_id, message_id, content).is_none() {
        settle_saved_prompt(session_id).map_err(VmError::Runtime)?;
    }
    let saved = save_prompt_on_arrival(session_id, message_id, content).await?;
    if held_prompt_says(session_id, message_id, content) == Some(false) {
        return Err(VmError::Runtime(format!(
            "message `{message_id}` is already saved with other content"
        )));
    }
    Ok(saved)
}

/// Open a run with its first message. A prompt saved by an earlier process is
/// known only to the store, so the run looks for its id there and continues the
/// row while nothing has answered it. Other content under the same id is a
/// message of its own.
pub(crate) async fn open_run(session_id: &str, message: serde_json::Value) -> Result<(), VmError> {
    if let Some(message_id) = message["messageId"].as_str() {
        if let (true, Some(store), Some(state_dir)) = (
            crate::agent_sessions::shows_waiting_prompt(session_id, message_id),
            crate::agent_sessions::journal_store(session_id),
            crate::agent_sessions::journal_state_dir(session_id),
        ) {
            let meta = store.describe(session_id).await.map_err(save_error)?;
            if let Waiting::Unanswered(saved) =
                find_waiting(&store, session_id, message_id, &meta).await?
            {
                if crate::agent_sessions::prompt_says(saved.message.clone(), &message["content"]) {
                    hold_again(session_id, message_id, saved, state_dir)?;
                }
            }
        }
    }
    crate::agent_sessions::inject_opening_message(session_id, json_to_vm_value(&message))
        .map_err(VmError::Runtime)
}

/// Hold a prompt that an earlier process stored.
fn hold_again(
    session_id: &str,
    message_id: &str,
    stored: StoredPrompt,
    state_dir: CanonicalStoreDir,
) -> Result<(), VmError> {
    let saved = SavedPrompt {
        message_id: message_id.to_string(),
        source_event_id: stored.source_event_id,
        event_id: stored.event_id,
        message: stored.message,
        run: None,
        state_dir,
        has_history: false,
        followers: 0,
    };
    crate::agent_sessions::hold_saved_prompt(session_id, saved, None).map_err(VmError::Runtime)
}

/// Take a prompt that a hook refused after it was saved back out of the
/// session's history.
pub(crate) fn withdraw_refused_prompt(session_id: &str) {
    crate::agent_sessions::withdraw_saved_prompt(session_id);
}

struct StoredPrompt {
    source_event_id: String,
    event_id: u64,
    message: serde_json::Value,
}

enum Waiting {
    /// The prompt is stored, and no reply or other prompt follows it.
    Unanswered(StoredPrompt),
    /// The prompt is part of the earlier history.
    Answered,
    Absent,
}

async fn find_waiting(
    store: &CanonicalStore,
    session_id: &str,
    message_id: &str,
    meta: &SessionMeta,
) -> Result<Waiting, VmError> {
    let Some(last) = meta.last_event_id else {
        return Ok(Waiting::Absent);
    };
    let events = store
        .read(
            session_id,
            ReadRange {
                from_event_id: Some(last.saturating_sub(TAIL_EVENTS - 1)),
                limit: Some(TAIL_EVENTS as usize),
                ..ReadRange::default()
            },
        )
        .await
        .map_err(save_error)?
        .events;
    let (history, _) = super::hydrate_events_with_publications(&events);
    let text = |message: &serde_json::Value, key: &str| message[key].as_str().map(str::to_string);
    let newest_first = history
        .messages
        .iter()
        .rev()
        .map(|message| (text(message, "role"), text(message, "messageId")));
    let Some(followers) = crate::agent_sessions::waiting_prompt(newest_first, message_id) else {
        let stored = history
            .messages
            .iter()
            .any(|message| message["role"] == "user" && message["messageId"] == message_id);
        return Ok(if stored {
            Waiting::Answered
        } else {
            Waiting::Absent
        });
    };
    let index = history.messages.len() - 1 - followers;
    let stored = history.source_event_ids[index].as_ref().and_then(|source| {
        let event = events
            .iter()
            .find(|event| event.headers.get("source_event_id") == Some(source))?;
        Some(StoredPrompt {
            source_event_id: source.clone(),
            event_id: event.event_id,
            message: history.messages[index].clone(),
        })
    });
    Ok(stored.map_or(Waiting::Absent, Waiting::Unanswered))
}

fn save_error(error: harn_session_store::StoreError) -> VmError {
    VmError::Runtime(format!("save prompt: {error}"))
}
