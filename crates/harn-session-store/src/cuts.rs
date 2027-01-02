//! Which rows of a chat left its history.

use std::ops::Range;

use crate::{EventId, SessionEventKind, StoredEvent};

/// Field of the row that records a cut: the number of the first row it removed.
/// A row that replaces older messages with a summary doesn't have it, because
/// those messages stay part of the chat.
pub const CUT_FROM_FIELD: &str = "cut_from_event_id";

/// Kind of the row that withdraws one message. Its `source_event_id` names it.
pub const MESSAGE_REMOVED_KIND: &str = "message_removed";

/// The rows stay in the store. Every reader that shows a chat, or offers a
/// place in it to return to, leaves out the ones named here.
#[derive(Clone, Debug, Default)]
pub struct HistoryCuts(Vec<Range<EventId>>);

impl HistoryCuts {
    /// `rows` are in order. Only cuts, withdrawals and the withdrawn messages
    /// matter, so a store may leave out the rest.
    pub(crate) fn of(rows: &[StoredEvent]) -> Self {
        let mut gone = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            match &row.kind {
                SessionEventKind::Compaction => {
                    let from = row.payload.get(CUT_FROM_FIELD).and_then(|at| at.as_u64());
                    gone.extend(from.map(|from| from..row.event_id));
                }
                SessionEventKind::Custom { custom_type } if custom_type == MESSAGE_REMOVED_KIND => {
                    if let Some(message) = withdrawn_prompt(&rows[..index], row) {
                        // The withdrawal goes too: it has the message's identity.
                        gone.extend([message, row].map(|row| row.event_id..row.event_id + 1));
                    }
                }
                _ => {}
            }
        }
        Self(gone)
    }

    pub fn removed(&self, event_id: EventId) -> bool {
        self.0.iter().any(|cut| cut.contains(&event_id))
    }
}

/// The person's message that `withdrawal` took back. A withdrawn answer stays
/// in the chat, because the person may have seen it arrive.
fn withdrawn_prompt<'a>(
    earlier: &'a [StoredEvent],
    withdrawal: &StoredEvent,
) -> Option<&'a StoredEvent> {
    let source = withdrawal.payload.get("source_event_id")?.as_str()?;
    let message = earlier.iter().rev().find(|row| {
        row.kind == SessionEventKind::Message
            && row.headers.get("source_event_id").map(String::as_str) == Some(source)
    })?;
    (message.actor.as_deref() == Some("user")).then_some(message)
}
