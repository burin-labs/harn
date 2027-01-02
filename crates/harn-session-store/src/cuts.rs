//! Which rows of a chat a later cut took out of its history.

use std::ops::Range;

use serde_json::Value;

use crate::{EventId, SessionEventKind, StoredEvent};

/// Field of the row that records a cut: the number of the first row it removed.
/// A row that replaces older messages with a summary doesn't have it, because
/// those messages stay part of the chat.
pub const CUT_FROM_FIELD: &str = "cut_from_event_id";

/// The rows stay in the store. Every reader that shows a chat, or offers a
/// place in it to return to, leaves out the ones named here.
#[derive(Clone, Debug, Default)]
pub struct HistoryCuts(Vec<Range<EventId>>);

impl HistoryCuts {
    pub(crate) fn of(rows: &[StoredEvent]) -> Self {
        let replaced = rows
            .iter()
            .filter(|row| row.kind == SessionEventKind::Compaction);
        Self::from_replacements(replaced.map(|row| (row.event_id, &row.payload)))
    }

    /// `replacements` are the number and payload of each row that replaced the
    /// model's history.
    pub(crate) fn from_replacements<'a>(
        replacements: impl IntoIterator<Item = (EventId, &'a Value)>,
    ) -> Self {
        let cuts = replacements
            .into_iter()
            .filter_map(|(at, payload)| Some(payload.get(CUT_FROM_FIELD)?.as_u64()?..at));
        Self(cuts.collect())
    }

    pub fn removed(&self, event_id: EventId) -> bool {
        self.0.iter().any(|cut| cut.contains(&event_id))
    }
}
