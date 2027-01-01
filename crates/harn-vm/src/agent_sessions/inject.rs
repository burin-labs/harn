//! Appending one message to a live session's transcript and its journal.

use super::{
    apply_transcript_with_budget, emit_identified_user_message_event, emit_llm_message_event,
    saved_prompt, SESSIONS,
};
use crate::value::{VmDictExt, VmValue};

/// Append a message dict to the session transcript. The message must
/// have at least a string `role`; anything else is merged verbatim.
///
/// Returns the index the message took in the session's message list. Callers
/// that record a typed receipt for the message they just injected (tool
/// results, which must name the call they answer) use it to bind the receipt
/// to the exact message rather than to "whatever came next".
pub fn inject_message(id: &str, message: VmValue) -> Result<usize, String> {
    inject_message_with_source(id, message).map(|receipt| receipt.message_index)
}

pub(crate) struct InjectedMessage {
    pub message_index: usize,
    pub source_event_id: String,
}

pub(crate) fn inject_message_with_source(
    id: &str,
    message: VmValue,
) -> Result<InjectedMessage, String> {
    inject_message_over(id, message, None)
}

/// Inject `message`, continuing the stored row of `saved` when there is one.
pub(super) fn inject_message_over(
    id: &str,
    message: VmValue,
    saved: Option<crate::agent_session_journal::SavedPrompt>,
) -> Result<InjectedMessage, String> {
    let Some(msg_dict) = message.as_dict().cloned() else {
        return Err("agent_session_inject: message must be a dict".into());
    };
    let role_ok = matches!(msg_dict.get("role"), Some(VmValue::String(_)));
    if !role_ok {
        return Err(
            "agent_session_inject: message must have a string `role` (user|assistant|tool_result|system)"
                .into(),
        );
    }
    SESSIONS.with(|s| {
        let mut map = s.borrow_mut();
        let Some(state) = map.get_mut(id) else {
            return Err(format!("agent_session_inject: unknown session id '{id}'"));
        };
        let dict = state
            .transcript
            .as_dict()
            .cloned()
            .unwrap_or_else(crate::value::DictMap::new);
        let mut messages: Vec<VmValue> = match dict.get("messages") {
            Some(VmValue::List(list)) => list.iter().cloned().collect(),
            _ => Vec::new(),
        };
        let mut events: Vec<VmValue> = match dict.get("events") {
            Some(VmValue::List(list)) => list.iter().cloned().collect(),
            _ => crate::llm::helpers::transcript_events_from_messages(&messages),
        };
        let new_message = VmValue::dict(msg_dict);
        let stored =
            saved.map(|saved| saved_prompt::continue_row(saved, &new_message, &messages, &events));
        let (message_index, event_index) = match &stored {
            Some(row) => (row.message_index, row.event_index),
            None => (messages.len(), events.len()),
        };
        let kept = stored.as_ref().filter(|row| !row.replaced);
        let mut transcript_event = crate::llm::helpers::transcript_event_from_message(&new_message);
        if let Some(row) = kept {
            transcript_event = saved_prompt::with_event_id(transcript_event, &row.source_event_id);
        }
        let source_event_id = transcript_event
            .as_dict()
            .and_then(|event| event.get("id"))
            .map(VmValue::display)
            .ok_or_else(|| "injected transcript event has no source identity".to_string())?;
        events.insert(event_index, transcript_event.clone());
        messages.insert(message_index, new_message);
        let mut next = dict;
        next.put("events", VmValue::List(std::sync::Arc::new(events)));
        next.put("messages", VmValue::List(std::sync::Arc::new(messages)));
        let persisted_message = next
            .get("messages")
            .and_then(|value| match value {
                VmValue::List(list) => list.get(message_index).cloned(),
                _ => None,
            })
            .unwrap_or(VmValue::Nil);
        apply_transcript_with_budget(state, VmValue::dict(next), "inject_message")?;
        saved_prompt::note_follower(state);
        if let Some(row) = stored.as_ref().filter(|row| row.replaced) {
            crate::agent_session_journal::enqueue_message_removed(
                &mut state.transcript_journal,
                row.source_event_id.clone(),
                None,
            );
        }
        if kept.is_none() {
            crate::agent_session_journal::enqueue_message(
                &mut state.transcript_journal,
                crate::llm::helpers::vm_value_to_json(&transcript_event),
                crate::llm::helpers::vm_value_to_json(&persisted_message),
            );
        }
        emit_identified_user_message_event(id, &persisted_message, &source_event_id);
        emit_llm_message_event(id, message_index, &persisted_message);
        Ok(InjectedMessage {
            message_index,
            source_event_id,
        })
    })
}
