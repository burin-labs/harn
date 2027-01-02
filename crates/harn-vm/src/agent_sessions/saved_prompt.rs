//! The live session's side of a prompt saved on arrival: who may save one, and
//! how the agent loop's opening message continues the stored row.

use super::metadata::is_turn_event;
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

/// Remember a stored prompt for the next agent loop. `written` is the store's
/// state after this process appended it. A history reloaded from the store
/// already holds the prompt. That copy is taken out, so the live transcript has
/// the prompt only once its loop opens, whatever shortens the history before.
pub(crate) fn hold_saved_prompt(
    id: &str,
    mut saved: SavedPrompt,
    written: Option<&harn_session_store::SessionMeta>,
) -> Result<(), String> {
    SESSIONS.with(|sessions| {
        let mut sessions = sessions.borrow_mut();
        let Some(state) = sessions.get_mut(id) else {
            return Ok(());
        };
        if let (Some(checkpoint), Some(meta)) = (&mut state.continuation_checkpoint, written) {
            *checkpoint = meta.into();
        }
        let mut messages = list_of(state, "messages").unwrap_or_default();
        let mut events = list_of(state, "events").unwrap_or_default();
        let copy = events
            .iter()
            .position(|event| text_field(event, "id").as_deref() == Some(&saved.source_event_id));
        if let Some(copy) = copy {
            let index = events[..copy]
                .iter()
                .filter(|event| is_turn_event(event))
                .count();
            if index < messages.len() {
                events.remove(copy);
                messages.remove(index);
                saved.followers = messages.len() - index;
                let mut next = state.transcript.as_dict().cloned().unwrap_or_default();
                next.put("events", VmValue::list(events));
                next.put("messages", VmValue::list(messages.clone()));
                state.replace_transcript(VmValue::dict(next))?;
            }
        }
        saved.has_history = messages.len() > saved.followers;
        state.canonical_store_dir = Some(saved.state_dir.clone());
        state.saved_prompt = Some(saved);
        Ok(())
    })
}

/// Whether the prompt held under `message_id` says `content`, or `None` when no
/// such prompt is held. The store may have masked a secret in its copy.
pub(crate) fn held_prompt_says(
    id: &str,
    message_id: &str,
    content: &serde_json::Value,
) -> Option<bool> {
    let held = held_prompt(id).filter(|held| held.message_id == message_id)?;
    Some(prompt_says(held.message, content))
}

/// The stored content of the prompt held under `message_id`.
pub(crate) fn held_prompt_content(id: &str, message_id: &str) -> Option<serde_json::Value> {
    let held = held_prompt(id).filter(|held| held.message_id == message_id)?;
    Some(held.message["content"].clone())
}

/// Whether a stored prompt says `content`, as sent or as the store masks it.
pub(crate) fn prompt_says(stored: serde_json::Value, content: &serde_json::Value) -> bool {
    let stored = plain_text(stored);
    let masked = crate::redact::current_policy().redact_json(content);
    let says = |content: &serde_json::Value| {
        plain_text(serde_json::json!({"content": content}))["content"] == stored["content"]
    };
    says(content) || says(&masked)
}

/// Whether the live transcript shows the prompt `message_id` without a reply
/// and no prompt is held, as after a restart between saving and its turn.
pub(crate) fn shows_waiting_prompt(id: &str, message_id: &str) -> bool {
    SESSIONS.with(|sessions| {
        let sessions = sessions.borrow();
        let Some(state) = sessions.get(id) else {
            return false;
        };
        let messages = list_of(state, "messages").unwrap_or_default();
        let newest_first = messages
            .iter()
            .rev()
            .map(|message| (text_field(message, "role"), message_id_of(message)));
        state.saved_prompt.is_none() && waiting_prompt(newest_first, message_id).is_some()
    })
}

/// How many messages follow the prompt `message_id` while it waits for its
/// reply. Messages a run adds on its own behalf carry no id and answer nothing.
pub(crate) fn waiting_prompt(
    newest_first: impl Iterator<Item = (Option<String>, Option<String>)>,
    message_id: &str,
) -> Option<usize> {
    let (followers, newest) = newest_waiting_prompt(newest_first)?;
    (newest == message_id).then_some(followers)
}

/// The prompt at the end of a history that waits for its reply, by its message
/// id, and how many messages follow it.
fn newest_waiting_prompt(
    newest_first: impl Iterator<Item = (Option<String>, Option<String>)>,
) -> Option<(usize, String)> {
    for (followers, (role, id)) in newest_first.enumerate() {
        if role.as_deref() != Some("user") {
            return None;
        }
        if let Some(id) = id {
            return Some((followers, id));
        }
    }
    None
}

/// The message id of the prompt the session ends with, while nothing has
/// answered it. A client shows it as unanswered and can continue or remove it.
pub fn unanswered_prompt(id: &str) -> Option<String> {
    unanswered_place(id).map(|(_, message_id)| message_id)
}

/// The unanswered prompt and how many messages stand before it.
pub(super) fn unanswered_place(id: &str) -> Option<(usize, String)> {
    if let Some(held) = held_prompt(id) {
        return Some((saved_prompt_index(id)?, held.message_id));
    }
    SESSIONS.with(|sessions| {
        let sessions = sessions.borrow();
        let messages = list_of(sessions.get(id)?, "messages")?;
        let newest_first = messages
            .iter()
            .rev()
            .map(|message| (text_field(message, "role"), message_id_of(message)));
        let (followers, message_id) = newest_waiting_prompt(newest_first)?;
        Some((messages.len() - 1 - followers, message_id))
    })
}

/// How many messages stand before the held prompt. Truncating the session to
/// that many takes the prompt back.
pub fn saved_prompt_index(id: &str) -> Option<usize> {
    SESSIONS.with(|sessions| {
        let sessions = sessions.borrow();
        let state = sessions.get(id)?;
        let followers = state.saved_prompt.as_ref()?.followers;
        let messages = list_of(state, "messages").map_or(0, |messages| messages.len());
        Some(messages.saturating_sub(followers))
    })
}

pub(super) fn held_prompt(id: &str) -> Option<SavedPrompt> {
    SESSIONS.with(|sessions| sessions.borrow().get(id)?.saved_prompt.clone())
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
    let message = crate::json_to_vm_value(&saved.message);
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

/// A message was added to the live transcript after the held prompt.
pub(super) fn note_follower(state: &mut SessionState) {
    if let Some(saved) = &mut state.saved_prompt {
        saved.followers += 1;
    }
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
/// a later reload agree.
pub(super) fn continue_row(
    saved: SavedPrompt,
    message: &VmValue,
    messages: &[VmValue],
    events: &[VmValue],
) -> StoredRow {
    let source_event_id = saved.source_event_id;
    let followers = saved.followers.min(messages.len());
    let unchanged = plain_text(vm_value_to_json(message)) == plain_text(saved.message);
    if !unchanged && followers == 0 {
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
        message_index: messages.len() - followers,
        event_index: first_of_last_turns(events, followers),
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

/// Where the last `count` messages begin among the transcript events.
fn first_of_last_turns(events: &[VmValue], count: usize) -> usize {
    let turns = events.iter().enumerate().rev();
    let mut turns = turns.filter(|(_, event)| is_turn_event(event));
    match count.checked_sub(1) {
        Some(before) => turns.nth(before).map_or(0, |(index, _)| index),
        None => events.len(),
    }
}

pub(super) fn with_event_id(event: VmValue, id: &str) -> VmValue {
    let mut event = event.as_dict().cloned().unwrap_or_default();
    event.put_str("id", id);
    VmValue::dict(event)
}

/// How many messages stand before the user message `message_id`. The first one
/// counts, so a message that was stored twice goes as a whole.
pub(super) fn user_message_place(id: &str, message_id: &str) -> Option<usize> {
    SESSIONS.with(|sessions| {
        let sessions = sessions.borrow();
        list_of(sessions.get(id)?, "messages")?
            .iter()
            .position(|message| {
                text_field(message, "role").as_deref() == Some("user")
                    && message_id_of(message).as_deref() == Some(message_id)
            })
    })
}

fn list_of(state: &SessionState, key: &str) -> Option<Vec<VmValue>> {
    match state.transcript.as_dict()?.get(key)? {
        VmValue::List(items) => Some(items.iter().cloned().collect()),
        _ => None,
    }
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
