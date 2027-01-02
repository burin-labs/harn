use super::*;
use crate::value::VmDictExt;

fn selected_reminder<'a>(
    event: &'a VmValue,
    requested: &HashSet<&str>,
) -> Option<&'a crate::value::DictMap> {
    event.as_dict().and_then(|fields|fields.get("reminder"))
        .and_then(VmValue::as_dict).filter(|reminder| {
            matches!(reminder.get("id"), Some(VmValue::String(id)) if requested.contains(id.as_str()))
        })
}

/// Borrow canonical reminder payloads directly. Unrelated history, system
/// prompt metadata and budget projections never need to be materialized for
/// final goal rendering. IDs select records; the actual stored envelope and
/// complete rendered goal block authorize any change to served content.
pub(crate) fn goal_envelope_reminders(
    id: &str,
    requested: &HashSet<&str>,
    pending: &[crate::llm::helpers::SystemReminder],
) -> std::collections::HashMap<String, crate::llm::helpers::SystemReminder> {
    let pending_goal = pending
        .iter()
        .any(|reminder| requested.contains(reminder.id.as_str()) && reminder.goal_pin.is_some());
    if !pending_goal {
        return Default::default();
    }
    SESSIONS.with(|sessions| {
        let sessions = sessions.borrow();
        let Some(state) = sessions.get(id) else {
            return Default::default();
        };
        let events = match state
            .transcript
            .as_dict()
            .and_then(|fields| fields.get("events"))
        {
            Some(VmValue::List(events)) => events.as_slice(),
            _ => &[],
        };
        let mut records = pending
            .iter()
            .filter(|reminder| {
                requested.contains(reminder.id.as_str()) && reminder.goal_pin.is_some()
            })
            .map(|reminder| (reminder.id.clone(), reminder.clone()))
            .collect::<std::collections::HashMap<_, _>>();
        for event in events {
            let Some(fields) = selected_reminder(event, requested) else {
                continue;
            };
            let Some(VmValue::String(id)) = fields.get("id") else {
                continue;
            };
            if !fields
                .get("goal_pin")
                .is_some_and(|value| !matches!(value, VmValue::Nil))
            {
                continue;
            }
            if records.contains_key(id.as_str()) {
                continue;
            }
            if let Some(reminder) = crate::llm::helpers::reminder_from_event(event) {
                records.insert(reminder.id.clone(), reminder);
            }
        }
        records
    })
}

/// Authenticate an envelope from the immutable stored message, before any
/// conditional block projection. Caller IDs are only a lookup hint.
pub(crate) fn canonical_directive_envelope_matches(id: &str, selected: &serde_json::Value) -> bool {
    let Some(role) = selected.get("role").and_then(serde_json::Value::as_str) else {
        return false;
    };
    let Some(content) = selected.get("content").and_then(serde_json::Value::as_str) else {
        return false;
    };
    let key = crate::llm::helpers::DIRECTIVE_IDS_KEY;
    let Some(ids) = selected.get(key).and_then(serde_json::Value::as_array) else {
        return false;
    };
    if ids.is_empty() {
        return false;
    }
    SESSIONS.with(|sessions| {
        let sessions = sessions.borrow();
        let Some(state) = sessions.get(id) else { return false };
        let Some(VmValue::List(messages)) = state.transcript.as_dict().and_then(|fields| fields.get("messages")) else { return false };
        messages.iter().any(|message| {
            let Some(fields) = message.as_dict() else { return false };
            if !matches!(fields.get("role"), Some(VmValue::String(value)) if value.as_str() == role)
                || !matches!(fields.get("content"), Some(VmValue::String(value)) if value.as_str() == content) {
                return false;
            }
            let Some(VmValue::List(stored_ids)) = fields.get(key) else { return false };
            ids.len() == stored_ids.len() && stored_ids.iter().zip(ids).all(|(stored, selected)| {
                matches!(stored, VmValue::String(value) if Some(value.as_str()) == selected.as_str())
            })
        })
    })
}

/// Snapshot a replay target only when the canonical writer can mutate it.
pub(crate) fn replay_transcript_snapshot(id: &str) -> Result<VmValue, String> {
    SESSIONS.with(|sessions| {
        let sessions = sessions.borrow();
        let state = sessions
            .get(id)
            .ok_or_else(|| format!("recorded transcript target session `{id}` is not open"))?;
        state.ensure_run_accepts_mutation("replace_transcript")?;
        Ok(state.transcript.clone())
    })
}

/// Apply a served dispatch's change through the transcript writer. A missing
/// live session refuses; closed ephemeral transcripts are validated separately.
pub(crate) fn replay_transcript_change(
    id: &str,
    fields: &std::collections::BTreeMap<String, crate::testbench::tape::FieldChange>,
) -> Result<(), String> {
    SESSIONS.with(|sessions| {
        let mut sessions = sessions.borrow_mut();
        let Some(state) = sessions.get_mut(id) else {
            return Err(format!(
                "recorded transcript target session `{id}` is not open"
            ));
        };
        let next = crate::run_tape::apply_transcript_change(&state.transcript, fields)?;
        state.replace_transcript(next)
    })
}

pub(crate) fn replay_reminder_snapshot(
    id: &str,
) -> Result<crate::testbench::tape::ReminderStateSnapshot, String> {
    SESSIONS.with(|sessions| {
        let sessions = sessions.borrow();
        let state = sessions
            .get(id)
            .ok_or_else(|| format!("recorded reminder target session `{id}` is not open"))?;
        state.ensure_run_accepts_mutation("replay_reminder_state")?;
        Ok(state.reminder_state_snapshot())
    })
}

pub(crate) fn replay_reminder_state(
    id: &str,
    before: &crate::testbench::tape::ReminderStateSnapshot,
    after: &crate::testbench::tape::ReminderStateSnapshot,
) -> Result<(), String> {
    before.validate_successor(after)?;
    SESSIONS.with(|sessions| {
        let mut sessions = sessions.borrow_mut();
        let state = sessions
            .get_mut(id)
            .ok_or_else(|| format!("recorded reminder target session `{id}` is not open"))?;
        state.ensure_run_accepts_mutation("replay_reminder_state")?;
        if state.reminder_state_snapshot() != *before {
            return Err(format!(
                "recorded reminder state for session `{id}` diverged"
            ));
        }
        state.revoked_reminder_ids = after.revoked_ids.iter().cloned().collect();
        state.expired_reminder_ids = after.expired_ids.iter().cloned().collect();
        state.touch();
        Ok(())
    })
}

/// Append a transcript event to the session without mutating its message list.
/// Used for orchestration-side lineage events (sub-agent spawn/completion,
/// workflow hooks, etc.) that should survive persistence and replay without
/// becoming model-visible conversation.
pub fn append_event(id: &str, event: VmValue) -> Result<(), String> {
    validate_session_event(&event, "agent_session_append_event")?;
    SESSIONS.with(|sessions| {
        let mut sessions = sessions.borrow_mut();
        let Some(state) = sessions.get_mut(id) else {
            return Err(format!(
                "agent_session_append_event: unknown session id '{id}'"
            ));
        };
        append_event_to_state(state, event, "append_event")
    })
}

/// Queue one terminal boundary for the active durable run.
///
/// Persistence can fail after the mutation has entered the journal. A retry
/// must flush that exact queued mutation rather than append a second terminal
/// record for the same run. Returns that retained record, including on retry.
pub(crate) fn append_terminal_event_once(id: &str, event: VmValue) -> Result<VmValue, String> {
    validate_session_event(&event, "agent_session_append_terminal_event")?;
    SESSIONS.with(|sessions| {
        let mut sessions = sessions.borrow_mut();
        let state = sessions.get_mut(id).ok_or_else(|| {
            format!("agent_session_append_terminal_event: unknown session id '{id}'")
        })?;
        let Some(journal) = state.transcript_journal.as_ref() else {
            return Err(format!(
                "agent_session_append_terminal_event: session '{id}' has no active journal"
            ));
        };
        if journal.terminal_queued() {
            return state
                .transcript
                .as_dict()
                .and_then(|transcript| transcript.get("events"))
                .and_then(|events| match events {
                    VmValue::List(events) => events.last().cloned(),
                    _ => None,
                })
                .ok_or_else(|| {
                    format!("agent_session_append_terminal_event: session '{id}' lost its terminal record")
                });
        }
        let cancelled = event.as_dict()
            .and_then(|event| event.get("metadata"))
            .and_then(VmValue::as_dict)
            .and_then(|metadata| metadata.get("final_status"))
            .is_some_and(|status| matches!(status, VmValue::String(value) if value.as_str() == "cancelled"));
        goal::finish_before_terminal(state, cancelled)?;
        append_event_to_state(state, event.clone(), "append_terminal_event")?;
        Ok(event)
    })
}

/// Queue an orchestration fact for durable session storage without projecting
/// it into the caller-visible transcript.
///
/// Lifecycle boundaries belong in the persisted event stream so run readers
/// can measure them, but they are not conversational transcript events and
/// must not reorder the system prompt or model-visible history.
pub(crate) fn append_journal_event(id: &str, event: VmValue) -> Result<(), String> {
    validate_session_event(&event, "agent_session_append_journal_event")?;
    let journal_event = crate::llm::helpers::vm_value_to_json(&event);
    SESSIONS.with(|sessions| {
        let mut sessions = sessions.borrow_mut();
        let Some(state) = sessions.get_mut(id) else {
            return Err(format!(
                "agent_session_append_journal_event: unknown session id '{id}'"
            ));
        };
        state.ensure_run_accepts_mutation("append_journal_event")?;
        crate::agent_session_journal::enqueue_audit_event(
            &mut state.transcript_journal,
            journal_event,
        );
        Ok(())
    })
}

/// Persist completed usage independently of transcript capacity. Retain the
/// existing bounded transcript projection for worker budgets and portable
/// snapshots when it fits; projection failure never discards the audit fact.
pub(crate) fn append_usage_event(id: &str, event: VmValue) -> Result<(), String> {
    validate_session_event(&event, "agent_session_append_usage_event")?;
    SESSIONS.with(|sessions| {
        let mut sessions = sessions.borrow_mut();
        let state = sessions.get_mut(id).ok_or_else(|| {
            format!("agent_session_append_usage_event: unknown session id '{id}'")
        })?;
        state.ensure_run_accepts_mutation("append_usage_event")?;
        let candidate = transcript_with_appended_event(&state.transcript, event.clone());
        if crate::agent_transcript_budget::transcript_fits_budget(
            &candidate,
            &state.transcript_budget_policy,
        ) {
            state.replace_transcript(candidate)?;
        }
        crate::agent_session_journal::enqueue_audit_event(
            &mut state.transcript_journal,
            crate::llm::helpers::vm_value_to_json(&event),
        );
        Ok(())
    })
}

pub(super) fn validate_session_event(event: &VmValue, action: &str) -> Result<(), String> {
    let Some(event_dict) = event.as_dict() else {
        return Err(format!("{action}: event must be a dict"));
    };
    if !matches!(event_dict.get("kind"), Some(VmValue::String(_))) {
        return Err(format!("{action}: event must have a string `kind`"));
    }
    Ok(())
}

pub(crate) fn append_event_to_state(
    state: &mut SessionState,
    event: VmValue,
    action: &str,
) -> Result<(), String> {
    let journal_event = crate::llm::helpers::vm_value_to_json(&event);
    apply_transcript_event_to_state(state, event, action)?;
    crate::agent_session_journal::enqueue_audit_event(&mut state.transcript_journal, journal_event);
    Ok(())
}

pub(crate) fn apply_transcript_event_to_state(
    state: &mut SessionState,
    event: VmValue,
    action: &str,
) -> Result<(), String> {
    let candidate = transcript_with_appended_event(&state.transcript, event);
    apply_transcript_with_budget(state, candidate, action)
}

fn transcript_with_appended_event(transcript: &VmValue, event: VmValue) -> VmValue {
    let dict = transcript
        .as_dict()
        .cloned()
        .unwrap_or_else(crate::value::DictMap::new);
    let mut events: Vec<VmValue> = match dict.get("events") {
        Some(VmValue::List(list)) => list.iter().cloned().collect(),
        _ => dict
            .get("messages")
            .and_then(|value| match value {
                VmValue::List(list) => Some(list.iter().cloned().collect::<Vec<_>>()),
                _ => None,
            })
            .map(|messages| crate::llm::helpers::transcript_events_from_messages(&messages))
            .unwrap_or_default(),
    };
    events.push(event);
    let mut next = dict;
    next.put("events", VmValue::list(events));
    VmValue::dict(next)
}

pub fn messages_json(id: &str) -> Vec<serde_json::Value> {
    SESSIONS.with(|s| {
        let map = s.borrow();
        let Some(state) = map.get(id) else {
            return Vec::new();
        };
        let Some(dict) = state.transcript.as_dict() else {
            return Vec::new();
        };
        match dict.get("messages") {
            Some(VmValue::List(list)) => list
                .iter()
                .map(crate::llm::helpers::vm_value_to_json)
                .collect(),
            _ => Vec::new(),
        }
    })
}

#[derive(Clone, Debug, Default)]
pub struct SessionPromptState {
    pub messages: Vec<serde_json::Value>,
    pub summary: Option<String>,
}

fn summary_message_json(summary: &str) -> serde_json::Value {
    serde_json::json!({
        "role": "user",
        "content": summary,
    })
}

fn messages_begin_with_summary(messages: &[serde_json::Value], summary: &str) -> bool {
    messages.first().is_some_and(|message| {
        message.get("role").and_then(|value| value.as_str()) == Some("user")
            && message.get("content").and_then(|value| value.as_str()) == Some(summary)
    })
}

/// Prompt-surface resume state for a persisted session.
///
/// Returns the compacted/rehydratable message list plus the transcript's
/// summary field. When the transcript carries a summary field but its
/// message list does not already begin with the compacted summary
/// message, this helper prepends one so session re-entry preserves the
/// same prompt surface the previous loop was actually using.
pub fn prompt_state_json(id: &str) -> SessionPromptState {
    SESSIONS.with(|s| {
        let map = s.borrow();
        let Some(state) = map.get(id) else {
            return SessionPromptState::default();
        };
        let Some(dict) = state.transcript.as_dict() else {
            return SessionPromptState::default();
        };
        let mut messages = match dict.get("messages") {
            Some(VmValue::List(list)) => list
                .iter()
                .map(crate::llm::helpers::vm_value_to_json)
                .collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        let summary = dict.get("summary").and_then(|value| match value {
            VmValue::String(text) if !text.trim().is_empty() => Some(text.to_string()),
            _ => None,
        });
        if let Some(summary_text) = summary.as_deref() {
            if !messages_begin_with_summary(&messages, summary_text) {
                messages.insert(0, summary_message_json(summary_text));
            }
        }
        SessionPromptState { messages, summary }
    })
}

pub(crate) fn canonical_prompt_snapshot(
    id: &str,
) -> Result<super::session_event::CompactionRecord, String> {
    use super::session_event::{CompactionRecord, TranscriptEvent, TranscriptKind};
    let transcript = super::transcript(id).ok_or_else(|| format!("unknown session '{id}'"))?;
    let messages = messages_json(id);
    let mut source_event_ids = transcript
        .as_dict()
        .and_then(|dict| dict.get("events"))
        .and_then(|events| match events {
            VmValue::List(events) => Some(events.as_ref()),
            _ => None,
        })
        .into_iter()
        .flatten()
        .map(|event| TranscriptEvent::from_json(crate::llm::helpers::vm_value_to_json(event)))
        .filter(|event| {
            matches!(
                event.kind,
                Some(TranscriptKind::Message | TranscriptKind::ToolResult)
            )
        })
        .map(|event| event.id)
        .collect::<Vec<_>>();
    if source_event_ids.len() != messages.len() {
        source_event_ids = vec![None; messages.len()];
    }
    Ok(CompactionRecord {
        messages,
        summary: prompt_state_json(id).summary,
        source_event_ids,
        cut_from_event_id: None,
    })
}

/// Overwrite the transcript for this session. Used by `agent_loop` on
/// exit to persist the synthesized transcript.
pub fn store_transcript(id: &str, transcript: VmValue) -> Result<(), String> {
    SESSIONS.with(|s| {
        let mut map = s.borrow_mut();
        let Some(state) = map.get_mut(id) else {
            return Err(format!(
                "agent_session_store_transcript: unknown session id '{id}'"
            ));
        };
        let transcript = transcript_with_session_metadata(transcript, state);
        let text_tool_call_seq = next_text_tool_call_seq_from_transcript(&transcript);
        apply_transcript_with_budget(state, transcript, "store_transcript")?;
        state.text_tool_call_seq = state.text_tool_call_seq.max(text_tool_call_seq);
        Ok(())
    })
}

pub(crate) struct PublishedReply {
    pub content: String,
    pub source_event_id: String,
}

/// Commit a transcript metadata change and its audit receipt atomically.
/// Publication must not masquerade as compaction or rewrite provider history.
pub(crate) fn settle_assistant_publication(
    id: &str,
    admitted: bool,
) -> Result<Option<PublishedReply>, String> {
    SESSIONS.with(|sessions| {
        let mut sessions = sessions.borrow_mut();
        let state = sessions
            .get_mut(id)
            .ok_or_else(|| format!("unknown session '{id}'"))?;
        let settled = crate::llm::assistant_publication::settle(&state.transcript, admitted);
        let Some((transcript, event)) = settled.mutation else {
            return Ok(None);
        };
        validate_session_event(&event, "assistant_publication")?;
        let source_event_id = event
            .as_dict()
            .and_then(|event| event.get("id"))
            .map(VmValue::display)
            .ok_or_else(|| "publication receipt has no source identity".to_string())?;
        let mut next = transcript_with_session_metadata(transcript, state)
            .as_dict()
            .cloned()
            .ok_or_else(|| "transcript must be a dict".to_string())?;
        let mut events = match next.get("events") {
            Some(VmValue::List(events)) => events.as_ref().clone(),
            _ => Vec::new(),
        };
        events.push(event.clone());
        next.put("events", VmValue::list(events));
        apply_transcript_with_budget(state, VmValue::dict(next), "assistant_publication")?;
        crate::agent_session_journal::enqueue_audit_event(
            &mut state.transcript_journal,
            crate::llm::helpers::vm_value_to_json(&event),
        );
        Ok(settled.reply.map(|content| PublishedReply {
            content,
            source_event_id,
        }))
    })
}

fn checkpoint_summary(checkpoint: &SessionTurnCheckpoint) -> SessionCheckpointSummary {
    SessionCheckpointSummary {
        checkpoint_id: checkpoint.checkpoint_id.clone(),
        before_message_count: checkpoint.before_message_count,
        after_message_count: checkpoint.after_message_count,
        fs_snapshot_ids: checkpoint.fs_snapshot_ids.clone(),
    }
}

fn checkpoint_error_status(error: SessionCheckpointError) -> &'static str {
    match error {
        SessionCheckpointError::UnknownSession => "unknown_session",
        SessionCheckpointError::TerminalSession => "terminal_session",
        SessionCheckpointError::NoCheckpoint => "no_checkpoint",
        SessionCheckpointError::NoRedo => "no_redo",
    }
}

pub fn checkpoint_status_name(error: SessionCheckpointError) -> &'static str {
    checkpoint_error_status(error)
}

/// Clear redo checkpoints after host-side workspace mutations that are not part
/// of the redo flow. Returns whether any redo state was discarded.
pub fn invalidate_redo(id: &str) -> bool {
    SESSIONS.with(|s| {
        let mut map = s.borrow_mut();
        let Some(state) = map.get_mut(id) else {
            return false;
        };
        let had_redo = !state.redo_stack.is_empty();
        state.redo_stack.clear();
        state.touch();
        had_redo
    })
}

/// Record a completed prompt turn boundary.
///
/// `before_transcript` must be captured immediately before the user turn
/// starts. The current live transcript becomes the redo target, and optional
/// `fs_snapshot_ids` name host-owned filesystem snapshots captured during the
/// turn. Harn owns the transcript stack; hosts own concrete file restoration.
pub fn record_completed_turn_checkpoint(
    id: &str,
    before_transcript: VmValue,
    fs_snapshot_ids: Vec<String>,
) -> Result<Option<SessionCheckpointSummary>, SessionCheckpointError> {
    SESSIONS.with(|s| {
        let mut map = s.borrow_mut();
        let Some(state) = map.get_mut(id) else {
            return Err(SessionCheckpointError::UnknownSession);
        };
        let after_transcript = transcript_with_session_metadata(state.transcript.clone(), state);
        let before_message_count = transcript_message_count(&before_transcript);
        let after_message_count = transcript_message_count(&after_transcript);
        if crate::values_equal(&before_transcript, &after_transcript) && fs_snapshot_ids.is_empty()
        {
            return Ok(None);
        }
        let checkpoint = SessionTurnCheckpoint {
            checkpoint_id: format!("turn_{}", uuid::Uuid::now_v7().simple()),
            completed_at: crate::orchestration::now_unix_seconds_text(),
            before_message_count,
            after_message_count,
            before_transcript,
            after_transcript,
            fs_snapshot_ids,
        };
        state.redo_stack.clear();
        state.completed_turn_checkpoints.push(checkpoint.clone());
        state.touch();
        Ok(Some(checkpoint_summary(&checkpoint)))
    })
}

pub fn rollback_plan(id: &str) -> Result<SessionCheckpointSummary, SessionCheckpointError> {
    SESSIONS.with(|s| {
        let map = s.borrow();
        let Some(state) = map.get(id) else {
            return Err(SessionCheckpointError::UnknownSession);
        };
        state
            .completed_turn_checkpoints
            .last()
            .map(checkpoint_summary)
            .ok_or(SessionCheckpointError::NoCheckpoint)
    })
}

pub fn redo_plan(id: &str) -> Result<SessionCheckpointSummary, SessionCheckpointError> {
    SESSIONS.with(|s| {
        let map = s.borrow();
        let Some(state) = map.get(id) else {
            return Err(SessionCheckpointError::UnknownSession);
        };
        state
            .redo_stack
            .last()
            .map(|entry| {
                let mut summary = checkpoint_summary(&entry.checkpoint);
                summary.fs_snapshot_ids = entry.redo_fs_snapshot_ids.clone();
                summary
            })
            .ok_or(SessionCheckpointError::NoRedo)
    })
}

pub fn rollback_last_completed_turn(
    id: &str,
    redo_fs_snapshot_ids: Vec<String>,
) -> Result<SessionCheckpointOutcome, SessionCheckpointError> {
    SESSIONS.with(|s| {
        let mut map = s.borrow_mut();
        let Some(state) = map.get_mut(id) else {
            return Err(SessionCheckpointError::UnknownSession);
        };
        state
            .ensure_run_accepts_mutation("rollback_last_completed_turn")
            .map_err(|_| SessionCheckpointError::TerminalSession)?;
        let Some(checkpoint) = state.completed_turn_checkpoints.pop() else {
            return Err(SessionCheckpointError::NoCheckpoint);
        };
        state
            .replace_transcript(checkpoint.before_transcript.clone())
            .expect("terminal state was checked before checkpoint mutation");
        state.redo_stack.push(SessionRedoEntry {
            checkpoint: checkpoint.clone(),
            redo_fs_snapshot_ids: redo_fs_snapshot_ids.clone(),
        });
        state.touch();
        Ok(SessionCheckpointOutcome {
            status: "rolled_back",
            checkpoint: checkpoint_summary(&checkpoint),
            redo_fs_snapshot_ids,
        })
    })
}

pub fn redo_last_rollback(id: &str) -> Result<SessionCheckpointOutcome, SessionCheckpointError> {
    SESSIONS.with(|s| {
        let mut map = s.borrow_mut();
        let Some(state) = map.get_mut(id) else {
            return Err(SessionCheckpointError::UnknownSession);
        };
        state
            .ensure_run_accepts_mutation("redo_last_rollback")
            .map_err(|_| SessionCheckpointError::TerminalSession)?;
        let Some(entry) = state.redo_stack.pop() else {
            return Err(SessionCheckpointError::NoRedo);
        };
        let checkpoint = entry.checkpoint;
        state
            .replace_transcript(checkpoint.after_transcript.clone())
            .expect("terminal state was checked before checkpoint mutation");
        state.completed_turn_checkpoints.push(checkpoint.clone());
        state.touch();
        Ok(SessionCheckpointOutcome {
            status: "redone",
            checkpoint: checkpoint_summary(&checkpoint),
            redo_fs_snapshot_ids: entry.redo_fs_snapshot_ids,
        })
    })
}

/// Remove malformed reminder events after their drop audit has been emitted.
/// Pending-reminder rendering scans the transcript on every LLM call; pruning
/// invalid entries makes the drop event one-shot instead of noisy per turn.
pub fn prune_invalid_reminder_events(id: &str) -> usize {
    SESSIONS.with(|s| {
        let mut map = s.borrow_mut();
        let Some(state) = map.get_mut(id) else {
            return 0;
        };
        let Some(dict) = state.transcript.as_dict().cloned() else {
            return 0;
        };
        let Some(VmValue::List(events)) = dict.get("events") else {
            return 0;
        };
        let mut pruned = 0_usize;
        let mut kept = Vec::with_capacity(events.len());
        for event in events.iter().cloned() {
            let is_reminder = event
                .as_dict()
                .and_then(|event| event.get("kind"))
                .map(VmValue::display)
                .as_deref()
                == Some(crate::llm::helpers::SYSTEM_REMINDER_EVENT_KIND);
            if !is_reminder {
                kept.push(event);
                continue;
            }
            let valid = crate::llm::helpers::reminder_from_event(&event)
                .is_some_and(|reminder| !reminder.body.trim().is_empty());
            if valid {
                kept.push(event);
            } else {
                pruned += 1;
            }
        }
        if pruned > 0 {
            let mut next = dict;
            next.put("events", VmValue::list(kept));
            if apply_transcript_with_budget(
                state,
                VmValue::dict(next),
                "prune_invalid_reminder_events",
            )
            .is_err()
            {
                return 0;
            }
        }
        pruned
    })
}

/// Apply the reminder TTL lifecycle that runs once per completed agent
/// turn. Reminders with `ttl_turns = 1` expire and are removed; larger
/// finite TTLs are decremented in place. Expiry audit events are emitted
/// to the active EventLog when one is installed.
pub fn apply_reminder_post_turn(id: &str, turn: i64) -> Result<serde_json::Value, String> {
    let report = SESSIONS.with(|s| {
        let mut map = s.borrow_mut();
        let Some(state) = map.get_mut(id) else {
            return Err(format!(
                "agent_session_apply_reminder_post_turn: unknown session id '{id}'"
            ));
        };
        let report = crate::llm::helpers::apply_reminder_post_turn(&state.transcript, turn);
        if report.decremented_count > 0 || !report.expired.is_empty() {
            if let Some(next) = report.transcript.clone() {
                apply_transcript_with_budget(state, next, "apply_reminder_post_turn")?;
            }
            for reminder in &report.expired {
                if state.expired_reminder_ids.insert(reminder.id.clone()) {
                    crate::run_tape::note_reminder_retirement(
                        id,
                        &reminder.id,
                        crate::run_tape::ReminderRetirement::Expired,
                        || state.reminder_state_snapshot(),
                    );
                }
            }
            state.touch();
        }
        Ok(report)
    })?;

    for reminder in &report.expired {
        let mut payload = crate::llm::helpers::reminder_lifecycle_payload(Some(id), reminder);
        if let Some(obj) = payload.as_object_mut() {
            obj.insert(
                "transcript_id".to_string(),
                serde_json::Value::String(id.to_string()),
            );
            obj.insert(
                "reason".to_string(),
                serde_json::Value::String("ttl".to_string()),
            );
            obj.insert(
                "ttl_turns_before".to_string(),
                serde_json::json!(&reminder.ttl_turns),
            );
            obj.insert("expired_at_turn".to_string(), serde_json::json!(turn));
        }
        crate::llm::helpers::emit_reminder_lifecycle_event(
            crate::llm::helpers::REMINDER_EXPIRED_EVENT_KIND,
            payload,
        );
    }

    Ok(serde_json::json!({
        "expired_count": report.expired.len(),
        "decremented_count": report.decremented_count,
        "remaining_count": report.remaining_count,
    }))
}

/// Inject a typed system reminder into the session transcript's event
/// stream. This mirrors `transcript.inject_reminder` for live sessions:
/// reminders with the same `dedupe_key` are replaced before the new
/// reminder event is appended.
pub fn inject_reminder(
    id: &str,
    reminder: crate::llm::helpers::SystemReminder,
) -> Result<ReminderInjectionReport, String> {
    inject_reminder_with_policy(id, reminder, false)
}

pub(crate) fn inject_provider_reminder(
    id: &str,
    reminder: crate::llm::helpers::SystemReminder,
) -> Result<ReminderInjectionReport, String> {
    inject_reminder_with_policy(id, reminder, true)
}

fn inject_reminder_with_policy(
    id: &str,
    reminder: crate::llm::helpers::SystemReminder,
    retain_unchanged_nonexpiring: bool,
) -> Result<ReminderInjectionReport, String> {
    let reminder_id = reminder.id.clone();
    let dedupe_key = reminder.dedupe_key.clone();
    let mut deduped_reminder_ids = Vec::new();
    let mut retained_reminder_id = None;
    let injected = SESSIONS.with(|s| {
        let mut map = s.borrow_mut();
        let Some(state) = map.get_mut(id) else {
            return Err(format!(
                "agent_session_inject_reminder: unknown session id '{id}'"
            ));
        };
        let dict = state
            .transcript
            .as_dict()
            .cloned()
            .unwrap_or_else(crate::value::DictMap::new);
        let mut events: Vec<VmValue> = match dict.get("events") {
            Some(VmValue::List(list)) => list.iter().cloned().collect(),
            _ => dict
                .get("messages")
                .and_then(|value| match value {
                    VmValue::List(list) => Some(list.iter().cloned().collect::<Vec<_>>()),
                    _ => None,
                })
                .map(|messages| crate::llm::helpers::transcript_events_from_messages(&messages))
                .unwrap_or_default(),
        };
        if retain_unchanged_nonexpiring
            && reminder.preserve_on_compact
            && reminder.ttl_turns.is_none()
        {
            if let Some(existing) = events
                .iter()
                .filter_map(crate::llm::helpers::reminder_from_event)
                .find(|existing| same_provider_reminder(existing, &reminder))
            {
                retained_reminder_id = Some(existing.id);
                return Ok(false);
            }
        }
        if let Some(expected_key) = dedupe_key.as_deref() {
            events.retain(|event| {
                let Some(existing) = crate::llm::helpers::reminder_from_event(event) else {
                    return true;
                };
                if existing.dedupe_key.as_deref() == Some(expected_key) {
                    deduped_reminder_ids.push(existing.id);
                    false
                } else {
                    true
                }
            });
        }
        events.push(crate::llm::helpers::transcript_reminder_event(&reminder));
        let mut next = dict;
        next.put("events", VmValue::list(events));
        apply_transcript_with_budget(state, VmValue::dict(next), "inject_reminder")?;
        state.touch();
        Ok(true)
    })?;

    if !injected {
        return Ok(ReminderInjectionReport {
            reminder_id: retained_reminder_id.unwrap_or(reminder_id),
            deduped_count: 0,
            injected: false,
        });
    }

    if !deduped_reminder_ids.is_empty() {
        let dropped_count = deduped_reminder_ids.len();
        crate::llm::helpers::emit_reminder_lifecycle_event(
            crate::llm::helpers::REMINDER_DEDUPED_EVENT_KIND,
            serde_json::json!({
                "session_id": id,
                "transcript_id": id,
                "reminder_id": &reminder_id,
                "replacing_id": &reminder_id,
                "replaced_id": deduped_reminder_ids.first(),
                "replaced_ids": &deduped_reminder_ids,
                "dedupe_key": &dedupe_key,
                "dropped_reminder_ids": &deduped_reminder_ids,
                "dropped_count": dropped_count,
            }),
        );
    }

    crate::llm::helpers::emit_reminder_lifecycle_event(
        crate::llm::helpers::REMINDER_INJECTED_EVENT_KIND,
        crate::llm::helpers::reminder_lifecycle_payload(Some(id), &reminder),
    );

    Ok(ReminderInjectionReport {
        reminder_id,
        deduped_count: deduped_reminder_ids.len(),
        injected: true,
    })
}

fn same_provider_reminder(
    existing: &crate::llm::helpers::SystemReminder,
    candidate: &crate::llm::helpers::SystemReminder,
) -> bool {
    let Some(dedupe_key) = candidate.dedupe_key.as_deref() else {
        return false;
    };
    let existing_tags: std::collections::BTreeSet<&str> =
        existing.tags.iter().map(String::as_str).collect();
    let candidate_tags: std::collections::BTreeSet<&str> =
        candidate.tags.iter().map(String::as_str).collect();
    existing.dedupe_key.as_deref() == Some(dedupe_key)
        && existing_tags == candidate_tags
        && existing.ttl_turns == candidate.ttl_turns
        && existing.preserve_on_compact == candidate.preserve_on_compact
        && existing.propagate == candidate.propagate
        && existing.role_hint == candidate.role_hint
        && existing.authority == candidate.authority
        && existing.source == candidate.source
        && existing.body == candidate.body
        && existing.originating_agent_id == candidate.originating_agent_id
        && existing.goal_pin == candidate.goal_pin
}

/// Stop future projection of a live session reminder.
///
/// Bridge-queued reminders are handled by the host builtin first. This
/// path owns transcript-injected reminders: removing the event stops
/// later turns from re-rendering it. After a successful removal the
/// reminder id is remembered so a second revoke reports `already_revoked`
/// rather than `unknown_reminder_id`. Expired ids report
/// `already_delivered`.
pub fn revoke_reminder(id: &str, reminder_id: &str) -> Result<&'static str, String> {
    SESSIONS.with(|s| {
        let mut map = s.borrow_mut();
        let Some(state) = map.get_mut(id) else {
            return Ok("unknown_reminder_id");
        };
        if state.revoked_reminder_ids.contains(reminder_id) {
            return Ok("already_revoked");
        }
        let dict = state
            .transcript
            .as_dict()
            .cloned()
            .unwrap_or_else(crate::value::DictMap::new);
        let mut events: Vec<VmValue> = match dict.get("events") {
            Some(VmValue::List(list)) => list.iter().cloned().collect(),
            _ => Vec::new(),
        };
        let before = events.len();
        events.retain(|event| {
            crate::llm::helpers::reminder_from_event(event)
                .map(|reminder| reminder.id != reminder_id)
                .unwrap_or(true)
        });
        if events.len() != before {
            let mut next = dict;
            next.put("events", VmValue::list(events));
            apply_transcript_with_budget(state, VmValue::dict(next), "revoke_reminder")?;
            if state.revoked_reminder_ids.insert(reminder_id.to_string()) {
                crate::run_tape::note_reminder_retirement(
                    id,
                    reminder_id,
                    crate::run_tape::ReminderRetirement::Revoked,
                    || state.reminder_state_snapshot(),
                );
            }
            state.touch();
            return Ok("revoked");
        }
        if state.expired_reminder_ids.contains(reminder_id) {
            return Ok("already_delivered");
        }
        Ok("unknown_reminder_id")
    })
}

/// Retire the goal pins frozen under the previous objective. The delivered
/// retarget's contract directive becomes the durable replacement goal pin.
pub(crate) fn retire_goal_pins(id: &str) -> Result<(), String> {
    let reminders = super::snapshot(id)
        .and_then(|snapshot| snapshot.as_dict().cloned())
        .and_then(|snapshot| snapshot.get("events").cloned())
        .and_then(|events| match events {
            VmValue::List(events) => Some(events),
            _ => None,
        })
        .map(|events| {
            events
                .iter()
                .filter_map(crate::llm::helpers::reminder_from_event)
                .filter(|reminder| {
                    reminder.goal_pin.is_none()
                        && reminder.tags.iter().any(|tag| tag == "pin")
                        && reminder.tags.iter().any(|tag| tag == "goal")
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    for reminder in reminders {
        revoke_reminder(id, &reminder.id)?;
    }
    Ok(())
}

/// Reset the transcript and goal, durable before returning. A live run's
/// journal carries it. Outside a run, the session's owning canonical store is
/// claimed under its writer lease and the reset is written there before memory
/// changes. The store is the one an earlier run in this process used, else the
/// one `options` (a run's options, or store configuration when `None`) resolve
/// to. If neither holds the session, only memory is reset: there is no history
/// this reset can reach. Other mutations are refused while the write is in
/// flight, so nothing can land between the planned and the applied reset.
pub async fn reset_session(
    id: &str,
    options: Option<&crate::value::DictMap>,
) -> Result<bool, crate::value::VmError> {
    use crate::value::VmError;
    let Some((live, known_dir)) = SESSIONS.with(|s| {
        s.borrow().get(id).map(|state| {
            (
                state.transcript_journal.is_some(),
                state.canonical_store_dir.clone(),
            )
        })
    }) else {
        return Ok(false);
    };
    if live {
        let reset = try_reset_transcript(id).map_err(VmError::Runtime)?;
        if reset {
            crate::agent_session_journal::flush(id).await?;
        }
        return Ok(reset);
    }
    let Some(journal) =
        crate::agent_session_journal::prepare_standalone(id, known_dir, options, "agent_reset")
            .await?
    else {
        return try_reset_transcript(id).map_err(VmError::Runtime);
    };
    let mut journal = Some(journal);
    let plan = SESSIONS
        .with(|s| {
            let mut map = s.borrow_mut();
            let Some(state) = map.get_mut(id) else {
                return Ok(None);
            };
            let plan = goal::plan_reset(state)?;
            state.reset_in_flight = true;
            Ok(Some(plan))
        })
        .map_err(VmError::Runtime)?;
    let Some(plan) = plan else {
        return Ok(false);
    };
    let in_flight = ResetInFlight(id);
    plan.enqueue(&mut journal);
    let written = match &journal {
        Some(journal) => crate::agent_session_journal::persist_standalone(id, journal).await,
        None => Ok(()),
    };
    drop(journal);
    drop(in_flight);
    SESSIONS.with(|s| {
        let mut map = s.borrow_mut();
        let Some(state) = map.get_mut(id) else {
            return written.map(|()| false);
        };
        written?;
        apply_reset(state, plan).map_err(VmError::Runtime)?;
        Ok(true)
    })
}

/// Clears a session's in-flight reset mark on every exit from the write,
/// including a dropped future or a panic.
struct ResetInFlight<'a>(&'a str);

impl Drop for ResetInFlight<'_> {
    fn drop(&mut self) {
        // Dropped only outside a sessions borrow, so this lock cannot self-deadlock.
        SESSIONS.with(|s| {
            if let Some(state) = s.borrow_mut().get_mut(self.0) {
                state.reset_in_flight = false;
            }
        });
    }
}

/// Memory-only reset for tests that exercise the in-memory transition alone.
#[cfg(test)]
pub(crate) fn reset_transcript_in_memory(id: &str) -> bool {
    matches!(try_reset_transcript(id), Ok(true))
}

fn try_reset_transcript(id: &str) -> Result<bool, String> {
    SESSIONS.with(|s| {
        let mut map = s.borrow_mut();
        let Some(state) = map.get_mut(id) else {
            return Ok(false);
        };
        let plan = goal::plan_reset(state)?;
        apply_reset(state, plan.clone())?;
        plan.enqueue(&mut state.transcript_journal);
        Ok(true)
    })
}

fn apply_reset(state: &mut SessionState, plan: goal::ResetPlan) -> Result<(), String> {
    state.replace_transcript(empty_transcript(&state.id))?;
    state.goal = plan.goal;
    state.tool_format = None;
    state.system_prompt = None;
    state.last_transcript_budget_action = None;
    state.completed_turn_checkpoints.clear();
    state.redo_stack.clear();
    state.text_tool_call_seq = 0;
    state.saved_prompt = None;
    *state.health = Default::default();
    state.touch();
    Ok(())
}
