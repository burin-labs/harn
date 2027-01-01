//! The live session's side of a prompt saved on arrival: who may save one, and
//! how the agent loop's opening message continues the stored row.

use super::{SessionState, SESSIONS};
use crate::agent_session_journal::{CanonicalStoreDir, JournalState, SavedPrompt};
use crate::llm::helpers::vm_value_to_json;
use crate::value::{VmDictExt, VmValue};

pub(crate) struct PromptSaveFacts {
    /// The store that holds this session's history, once anything was written.
    pub known_store: Option<CanonicalStoreDir>,
    pub messages: usize,
    pub newest_message_id: Option<String>,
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
        let messages = messages_of(state);
        Some(PromptSaveFacts {
            known_store: state.canonical_store_dir.clone(),
            messages: messages.len(),
            newest_message_id: messages.last().and_then(message_id_of),
            parent_id: state.parent_id.clone(),
        })
    })
}

/// Remember a stored prompt for the next agent loop. `written` is the store's
/// state after this process appended it.
pub(crate) fn hold_saved_prompt(
    id: &str,
    saved: SavedPrompt,
    written: Option<&harn_session_store::SessionMeta>,
) {
    SESSIONS.with(|sessions| {
        if let Some(state) = sessions.borrow_mut().get_mut(id) {
            if let (Some(checkpoint), Some(meta)) = (&mut state.continuation_checkpoint, written) {
                *checkpoint = meta.into();
            }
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
    super::inject_message_over(id, message, saved).map(|_| ())
}

/// Close out a prompt whose turn ended before any agent loop opened with it.
/// It is stored, so the live transcript shows it to later turns as well.
pub fn settle_saved_prompt(id: &str) -> Result<(), String> {
    let saved = SESSIONS.with(|sessions| sessions.borrow_mut().get_mut(id)?.saved_prompt.take());
    let Some(saved) = saved else {
        return Ok(());
    };
    let message = crate::stdlib::json_to_vm_value(&saved.message);
    super::inject_message_over(id, message, Some(saved)).map(|_| ())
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

/// What the opening message means for the row already in the store.
pub(super) enum StoredRow {
    Kept { source_event_id: String },
    Replaced { source_event_id: String },
}

impl StoredRow {
    /// Withdraw a replaced row; the caller appends the new message after it,
    /// and one flush writes both.
    pub(super) fn record(&self, journal: &mut Option<JournalState>) {
        if let Self::Replaced { source_event_id } = self {
            crate::agent_session_journal::enqueue_message_removed(
                journal,
                source_event_id.clone(),
                None,
            );
        }
    }
}

/// Decide whether the stored row already is the opening message, or a changed
/// version replaces it. Only the newest message may be replaced. A history
/// reloaded from the store already ends with the row, so that copy is dropped
/// here and the caller adds the message once.
pub(super) fn continue_row(
    saved: SavedPrompt,
    message: &VmValue,
    messages: &mut Vec<VmValue>,
    events: &mut Vec<VmValue>,
) -> StoredRow {
    let source_event_id = saved.source_event_id;
    let is_row = |event: &VmValue| text_field(event, "id").as_ref() == Some(&source_event_id);
    if events.iter().any(is_row) {
        let copy = messages
            .iter()
            .rposition(|message| message_id_of(message).as_ref() == Some(&saved.message_id));
        if let Some(index) = copy {
            messages.remove(index);
            events.retain(|event| !is_row(event));
        }
    }
    if vm_value_to_json(message) == saved.message {
        return StoredRow::Kept { source_event_id };
    }
    if messages.len() != saved.position {
        crate::events::log_error(
            "agent.saved_prompt",
            &format!(
                "message `{}` changed after other messages followed it; its stored text stays",
                saved.message_id
            ),
        );
        return StoredRow::Kept { source_event_id };
    }
    StoredRow::Replaced { source_event_id }
}

pub(super) fn with_event_id(event: VmValue, id: &str) -> VmValue {
    let mut event = event.as_dict().cloned().unwrap_or_default();
    event.put_str("id", id);
    VmValue::dict(event)
}

fn messages_of(state: &SessionState) -> Vec<VmValue> {
    match state
        .transcript
        .as_dict()
        .and_then(|transcript| transcript.get("messages"))
    {
        Some(VmValue::List(messages)) => messages.iter().cloned().collect(),
        _ => Vec::new(),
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
