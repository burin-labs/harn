//! The live session's side of a prompt saved on arrival: who may save one, and
//! how the agent loop's opening message continues the stored row.

use super::{SessionState, SESSIONS};
use crate::agent_session_journal::{CanonicalStoreDir, SavedPrompt};
use crate::llm::helpers::{vm_value_to_json, MessageView};
use crate::value::{VmDictExt, VmValue};

pub(crate) struct PromptSaveFacts {
    /// The store that holds this session's history, once anything was written.
    pub known_store: Option<CanonicalStoreDir>,
    pub messages: usize,
    pub parent_id: Option<String>,
}

/// What saving a prompt needs from the live session, or `None` while a run, a
/// reset or a fork's first journal owns what is written next.
pub(crate) fn prompt_save_facts(id: &str) -> Option<PromptSaveFacts> {
    SESSIONS.with(|sessions| {
        let sessions = sessions.borrow();
        let state = sessions.get(id)?;
        if state.transcript_journal.is_some()
            || state.reset_in_flight
            || state.goal_pending_fork
            || state.saved_prompt.is_some()
        {
            return None;
        }
        Some(PromptSaveFacts {
            known_store: state.canonical_store_dir.clone(),
            messages: list_of(state, "messages").map_or(0, |messages| messages.len()),
            parent_id: state.parent_id.clone(),
        })
    })
}

/// Remember a stored prompt, the newest message of its session, for the next
/// agent loop. `written` is the store's state after this process appended it.
pub(crate) fn hold_saved_prompt(
    id: &str,
    mut saved: SavedPrompt,
    written: Option<&harn_session_store::SessionMeta>,
) {
    SESSIONS.with(|sessions| {
        if let Some(state) = sessions.borrow_mut().get_mut(id) {
            if let (Some(checkpoint), Some(meta)) = (&mut state.continuation_checkpoint, written) {
                *checkpoint = meta.into();
            }
            let messages = list_of(state, "messages").map_or(0, |messages| messages.len());
            let events = list_of(state, "events");
            // A history reloaded from the store already ends with the prompt.
            let loaded = events
                .as_ref()
                .and_then(|events| event_index(events, &saved.source_event_id));
            saved.position = messages - usize::from(loaded.is_some());
            saved.event_position =
                loaded.unwrap_or_else(|| events.map_or(messages, |events| events.len()));
            state.canonical_store_dir = Some(saved.state_dir.clone());
            state.saved_prompt = Some(saved);
        }
    });
}

/// The stored prompt a starting run answers. Its run identity goes to this
/// run alone.
pub(crate) fn adopt_saved_prompt(id: &str) -> Option<SavedPrompt> {
    SESSIONS.with(|sessions| {
        let mut sessions = sessions.borrow_mut();
        let saved = sessions.get_mut(id)?.saved_prompt.as_mut()?;
        let adopted = saved.clone();
        saved.run = None;
        Some(adopted)
    })
}

/// Add the message an agent loop opens with. When it is the prompt saved on
/// arrival, the stored row stays the only one.
pub(crate) fn inject_opening_message(id: &str, message: VmValue) -> Result<(), String> {
    let message_id = message_id_of(&message);
    let saved = SESSIONS.with(|sessions| {
        let mut sessions = sessions.borrow_mut();
        let state = sessions.get_mut(id)?;
        let journal = state.transcript_journal.as_mut()?;
        let saved = state.saved_prompt.as_ref()?;
        if Some(&saved.message_id) != message_id.as_ref() || journal.state_dir() != &saved.state_dir
        {
            return None;
        }
        journal.begin_at(saved.event_id);
        state.saved_prompt.take()
    });
    super::inject::inject_message_over(id, message, saved).map(|_| ())
}

/// Close out a prompt whose turn ended before any agent loop opened with it.
/// It is stored, so the live transcript shows it to later turns as well.
pub fn settle_saved_prompt(id: &str) -> Result<(), String> {
    let saved = SESSIONS.with(|sessions| sessions.borrow_mut().get_mut(id)?.saved_prompt.take());
    let Some(saved) = saved else {
        return Ok(());
    };
    let message = crate::stdlib::json_to_vm_value(&saved.message);
    super::inject::inject_message_over(id, message, Some(saved)).map(|_| ())
}

/// Take a refused prompt back out of the session's history.
pub(crate) fn withdraw_saved_prompt(id: &str) {
    SESSIONS.with(|sessions| {
        if let Some(state) = sessions.borrow_mut().get_mut(id) {
            if let Some(saved) = state.saved_prompt.take() {
                crate::agent_session_journal::enqueue_message_removed(
                    &mut state.transcript_journal,
                    saved.source_event_id,
                    None,
                );
            }
        }
    });
}

/// How a message continues the row already in the store.
pub(super) struct StoredRow {
    pub source_event_id: String,
    /// The message is a changed version: the row is withdrawn and the caller
    /// appends the message after it. One flush writes both.
    pub replaced: bool,
    pub message_index: usize,
    pub event_index: usize,
}

/// Decide whether the stored row already is `message`, or a changed version
/// replaces it. Only the newest message may be replaced. A kept row goes where
/// the store has it, ahead of messages that followed it, so the live order and
/// a later reload agree. A history reloaded from the store already holds the
/// row, so that copy is dropped here and the caller adds the message once.
pub(super) fn continue_row(
    saved: SavedPrompt,
    message: &VmValue,
    messages: &mut Vec<VmValue>,
    events: &mut Vec<VmValue>,
) -> StoredRow {
    let source_event_id = saved.source_event_id;
    if let Some(copy) = event_index(events, &source_event_id) {
        events.remove(copy);
        messages.remove(saved.position);
    }
    let unchanged = plain_text(vm_value_to_json(message)) == plain_text(saved.message);
    let followed = messages.len() != saved.position;
    if !unchanged && !followed {
        return StoredRow {
            source_event_id,
            replaced: true,
            message_index: messages.len(),
            event_index: events.len(),
        };
    }
    if !unchanged {
        // This run answers the changed text. A reload brings back the stored one.
        crate::events::log_error(
            "agent.saved_prompt",
            &format!(
                "message `{}` changed after other messages followed it; its stored text stays",
                saved.message_id
            ),
        );
    }
    StoredRow {
        source_event_id,
        replaced: false,
        message_index: saved.position.min(messages.len()),
        event_index: saved.event_position.min(events.len()),
    }
}

/// The message with text-only content blocks written as their text. A pipeline
/// may open with the blocks a client sent or with their text; both say the same.
fn plain_text(mut message: serde_json::Value) -> serde_json::Value {
    let only_text = message["content"]
        .as_array()
        .is_some_and(|blocks| blocks.iter().all(|block| block["type"] == "text"));
    if only_text {
        message["content"] = message.content_text().into();
    }
    message
}

pub(super) fn with_event_id(event: VmValue, id: &str) -> VmValue {
    let mut event = event.as_dict().cloned().unwrap_or_default();
    event.put_str("id", id);
    VmValue::dict(event)
}

fn list_of(state: &SessionState, key: &str) -> Option<Vec<VmValue>> {
    match state.transcript.as_dict()?.get(key)? {
        VmValue::List(items) => Some(items.iter().cloned().collect()),
        _ => None,
    }
}

fn event_index(events: &[VmValue], id: &str) -> Option<usize> {
    events
        .iter()
        .position(|event| text_field(event, "id").as_deref() == Some(id))
}

fn message_id_of(message: &VmValue) -> Option<String> {
    text_field(message, "messageId")
}

fn text_field(value: &VmValue, key: &str) -> Option<String> {
    match value.as_dict()?.get(key)? {
        VmValue::String(text) => Some(text.to_string()),
        _ => None,
    }
}
