use super::*;
use crate::value::VmDictExt;

/// Truncate stored prompt history before acknowledging the host operation.
/// The run writer lease refuses a still-active prompt instead of racing its
/// journal. VM-only sessions retain the synchronous transcript operation.
pub async fn truncate_canonical(
    store: &dyn harn_session_store::SessionStore,
    store_dir: &Path,
    id: &str,
    keep_first: usize,
) -> Result<Option<SessionTruncateResult>, crate::value::VmError> {
    truncate_canonical_to(store, store_dir, id, || Ok(keep_first)).await
}

/// Remove the unanswered prompt `message_id` from the stored history. A prompt
/// that has its reply, or that isn't there, is refused and nothing changes.
pub async fn remove_unanswered_prompt(
    store: &dyn harn_session_store::SessionStore,
    store_dir: &Path,
    id: &str,
    message_id: &str,
) -> Result<Option<SessionTruncateResult>, crate::value::VmError> {
    truncate_canonical_to(store, store_dir, id, || {
        saved_prompt::unanswered_place(id)
            .filter(|(_, unanswered)| unanswered == message_id)
            .map(|(before, _)| before)
            .ok_or_else(|| format!("no unanswered message `{message_id}` is saved in this session"))
    })
    .await
}

/// Cut the stored history back to before the user message `message_id`, whether
/// or not it was answered. An id the history doesn't show is refused and
/// nothing changes.
pub async fn truncate_before_message(
    store: &dyn harn_session_store::SessionStore,
    store_dir: &Path,
    id: &str,
    message_id: &str,
) -> Result<Option<SessionTruncateResult>, crate::value::VmError> {
    truncate_canonical_to(store, store_dir, id, || {
        saved_prompt::user_message_place(id, message_id)
            .ok_or_else(|| format!("no message `{message_id}` is in this session's history"))
    })
    .await
}

/// `keep_first` is asked once the live transcript is the one to be shortened.
async fn truncate_canonical_to(
    store: &dyn harn_session_store::SessionStore,
    store_dir: &Path,
    id: &str,
    keep_first: impl Fn() -> Result<usize, String>,
) -> Result<Option<SessionTruncateResult>, crate::value::VmError> {
    use crate::value::VmError;
    use harn_session_store::{SessionWriteLease, StoreError};

    if !exists(id) {
        return Ok(None);
    }
    let _writer = SessionWriteLease::try_acquire(store_dir, id)
        .map_err(|error| VmError::Runtime(format!("canonical session truncate: {error}")))?;
    let only_live = || truncate(id, keep_first()?);
    match store.describe(id).await {
        Ok(meta) if !meta.has_canonical_journal() => {
            return only_live().map_err(VmError::Runtime);
        }
        Ok(_) => {}
        Err(StoreError::NotFound(_)) => return only_live().map_err(VmError::Runtime),
        Err(error) => {
            return Err(VmError::Runtime(format!(
                "canonical session truncate: {error}"
            )))
        }
    }
    let events = store
        .read_all(id)
        .await
        .map_err(|error| VmError::Runtime(format!("canonical session truncate: {error}")))?;
    let places: Vec<(Option<String>, _)> = events
        .iter()
        .map(|event| {
            (
                event.headers.get("source_event_id").cloned(),
                event.event_id,
            )
        })
        .collect();
    let hydrated = crate::agent_session_journal::hydrate_events(events);
    // Reloading the stored history lets go of a prompt saved on arrival. It is
    // held again below unless the truncation took it out of the store.
    let held = saved_prompt::held_prompt(id);
    hydrated.restore(id).map_err(VmError::Runtime)?;
    let previous =
        snapshot(id).ok_or_else(|| VmError::Runtime(format!("unknown session '{id}'")))?;
    let hold_again = || match held {
        Some(saved) => hold_saved_prompt(id, saved, None).map_err(VmError::Runtime),
        None => Ok(()),
    };
    let keep_first = match keep_first() {
        Ok(keep_first) => keep_first,
        Err(refused) => {
            hold_again()?;
            return Err(VmError::Runtime(refused));
        }
    };
    let outcome = truncate_outcome(id, keep_first).map_err(VmError::Runtime)?;
    if let Some(outcome) = &outcome {
        let result = &outcome.result;
        if result.removed_turn_count > 0 {
            // Messages a summary stands for have no row of their own in the
            // history. Cutting to the very start takes them along.
            let first_removed = match result.kept_turn_count {
                0 => places.iter().find(|(source, _)| source.is_some()),
                kept => hydrated
                    .source_event_ids
                    .iter()
                    .skip(kept)
                    .find(|source| source.is_some())
                    .and_then(|first| places.iter().find(|(source, _)| source == first)),
            };
            let cut_from = first_removed.map(|(_, event_id)| *event_id);
            let event = crate::agent_session_journal::messages_replaced_event(
                messages_json(id),
                None,
                hydrated
                    .source_event_ids
                    .into_iter()
                    .take(result.kept_turn_count)
                    .collect(),
                cut_from,
            );
            if let Err(error) = store.append(id, event).await {
                store_transcript(id, previous).map_err(VmError::Runtime)?;
                hold_again()?;
                return Err(VmError::Runtime(format!(
                    "canonical session truncate: {error}"
                )));
            }
        } else {
            hold_again()?;
        }
    }
    Ok(outcome.map(|outcome| report_truncated(id, outcome)))
}

/// Truncate the session transcript to the first `keep_first` messages.
pub fn truncate(id: &str, keep_first: usize) -> Result<Option<SessionTruncateResult>, String> {
    Ok(truncate_outcome(id, keep_first)?.map(|outcome| report_truncated(id, outcome)))
}

fn truncate_outcome(id: &str, keep_first: usize) -> Result<Option<SessionTruncateOutcome>, String> {
    SESSIONS.with(|sessions| {
        let mut sessions = sessions.borrow_mut();
        let Some(state) = sessions.get_mut(id) else {
            return Ok(None);
        };
        truncate_state(state, keep_first)
    })
}

fn report_truncated(id: &str, outcome: SessionTruncateOutcome) -> SessionTruncateResult {
    if outcome.result.removed_turn_count > 0 {
        crate::boundary::BoundaryFailure::new(
            crate::boundary::BoundaryId::SessionTranscript,
            crate::boundary::BoundaryFailureKind::Truncated,
            "agent session transcript was truncated to its leading messages",
        )
        .with_count(outcome.result.removed_turn_count)
        .with_dropped_bytes(outcome.dropped_bytes)
        .in_session(id)
        .report();
    }
    outcome.result
}

pub(super) struct SessionTruncateOutcome {
    result: SessionTruncateResult,
    dropped_bytes: usize,
}

pub(super) fn truncate_state(
    state: &mut SessionState,
    keep_first: usize,
) -> Result<Option<SessionTruncateOutcome>, String> {
    let dict = state
        .transcript
        .as_dict()
        .cloned()
        .unwrap_or_else(crate::value::DictMap::new);
    let messages: Vec<VmValue> = match dict.get("messages") {
        Some(VmValue::List(list)) => list.iter().cloned().collect(),
        _ => Vec::new(),
    };
    let existing_events = match dict.get("events") {
        Some(VmValue::List(list)) => Some(list.iter().cloned().collect::<Vec<_>>()),
        _ => None,
    };
    let kept_turn_count = keep_first.min(messages.len());
    let removed_turn_count = messages.len().saturating_sub(kept_turn_count);
    let dropped_bytes = messages[kept_turn_count..]
        .iter()
        .map(|message| crate::llm::vm_value_to_json(message).to_string().len())
        .sum();
    let mut new_tip_turn_id = existing_events
        .as_ref()
        .map(|events| turn_event_id_for_count(events, kept_turn_count))
        .unwrap_or_else(|| {
            let events = crate::llm::helpers::transcript_events_from_messages(&messages);
            turn_event_id_for_count(&events, kept_turn_count)
        });

    if removed_turn_count > 0 {
        let retained: Vec<VmValue> = messages.into_iter().take(kept_turn_count).collect();
        let retained_events = match existing_events {
            Some(events) => {
                let keep_event_count = event_prefix_len_for_messages(&events, kept_turn_count);
                events.into_iter().take(keep_event_count).collect()
            }
            None => crate::llm::helpers::transcript_events_from_messages(&retained),
        };
        new_tip_turn_id = turn_event_id_for_count(&retained_events, kept_turn_count);
        let mut next = dict;
        next.put("events", VmValue::list(retained_events));
        next.put("messages", VmValue::list(retained));
        next.remove("summary");
        apply_transcript_with_budget(state, VmValue::dict(next), "truncate")?;
        if let Some(saved) = &mut state.saved_prompt {
            saved.followers = saved.followers.saturating_sub(removed_turn_count);
        }
    }
    state.touch();
    Ok(Some(SessionTruncateOutcome {
        result: SessionTruncateResult {
            kept_turn_count,
            removed_turn_count,
            new_tip_turn_id,
        },
        dropped_bytes,
    }))
}

/// Keep only the last `keep_last` messages in a live session.
pub fn trim(id: &str, keep_last: usize) -> Result<Option<usize>, String> {
    let outcome = SESSIONS.with(|sessions| {
        let mut sessions = sessions.borrow_mut();
        let Some(state) = sessions.get_mut(id) else {
            return Ok::<_, String>(None);
        };
        let Some(dict) = state.transcript.as_dict().cloned() else {
            return Ok::<_, String>(None);
        };
        let messages: Vec<VmValue> = match dict.get("messages") {
            Some(VmValue::List(list)) => list.iter().cloned().collect(),
            _ => Vec::new(),
        };
        let start = messages.len().saturating_sub(keep_last);
        let dropped_bytes = messages[..start]
            .iter()
            .map(|message| crate::llm::vm_value_to_json(message).to_string().len())
            .sum();
        let retained: Vec<VmValue> = messages.into_iter().skip(start).collect();
        let kept = retained.len();
        let mut next = dict;
        next.put(
            "events",
            VmValue::list(crate::llm::helpers::transcript_events_from_messages(
                &retained,
            )),
        );
        next.put("messages", VmValue::list(retained));
        apply_transcript_with_budget(state, VmValue::dict(next), "trim")?;
        Ok(Some((kept, start, dropped_bytes)))
    })?;
    let Some((kept, dropped_count, dropped_bytes)) = outcome else {
        return Ok(None);
    };
    if dropped_count > 0 {
        crate::boundary::BoundaryFailure::new(
            crate::boundary::BoundaryId::SessionTranscript,
            crate::boundary::BoundaryFailureKind::Truncated,
            "agent session transcript was trimmed to its trailing messages",
        )
        .with_count(dropped_count)
        .with_dropped_bytes(dropped_bytes)
        .in_session(id)
        .report();
    }
    Ok(Some(kept))
}
