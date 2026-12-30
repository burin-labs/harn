//! The one Server-Sent Events framing owner for provider and MCP responses.
//!
//! [`EventStream`] applies the WHATWG `text/event-stream` rules to any byte
//! stream: one optional leading byte order mark, `data:` with or without a
//! following space, CRLF/CR/LF line ends, `:` comments, and several `data:`
//! lines joined with `\n` into one message that is dispatched at the blank
//! line. Consumers read whole frames instead of re-deriving that from raw
//! lines. A line that is not UTF-8 is an error, not replacement characters.
//!
//! [`SseFrames`] adds two deliberate leniencies, both for providers and
//! gateways that do not follow the spec to the letter:
//!
//! - A stream that ends, or fails, mid-event still delivers that event. The
//!   source is followed by a blank line, so the last `data:` line is not lost
//!   (the WHATWG rule would discard it) and bytes received before a read
//!   error still count as partial output.
//! - Consecutive `data:` lines with no blank line between them join into text
//!   that is not one JSON document while each line is. Such a frame is split
//!   back into one frame per line, which is how a line-per-event gateway
//!   reads. A payload that is valid JSON, however many lines it spans, stays
//!   whole.

use std::collections::VecDeque;
use std::io;
use std::pin::Pin;
use std::str::Utf8Error;
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use futures::{Stream, StreamExt};
use tokio::io::AsyncRead;
use tokio_util::io::ReaderStream;

const BYTE_ORDER_MARK: &[u8] = b"\xEF\xBB\xBF";

/// One dispatched message of an event stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SseMessage {
    /// The `event:` name, `message` when the server sent none.
    pub event: String,
    /// The `data:` lines joined with `\n`.
    pub data: String,
    /// The last `id:` the stream has sent, which outlives its message.
    pub id: String,
    /// The `retry:` delay sent with this message.
    pub retry: Option<Duration>,
}

#[derive(Debug)]
pub(crate) enum EventStreamError<E> {
    Utf8(Utf8Error),
    Transport(E),
}

/// Turns bytes, however they are split across reads, into messages.
#[derive(Default)]
struct EventParser {
    buffer: Vec<u8>,
    /// Bytes at the front of `buffer` already known to hold no line end.
    scanned: usize,
    /// Set once the first bytes have been checked for a byte order mark.
    started: bool,
    /// The last line ended in CR, so an LF that follows belongs to it.
    skip_line_feed: bool,
    event: String,
    data: String,
    id: String,
    retry: Option<Duration>,
}

impl EventParser {
    fn push(&mut self, chunk: &[u8]) {
        self.buffer.extend_from_slice(chunk);
    }

    /// The next complete message, or `None` until more bytes arrive.
    fn next_message(&mut self) -> Result<Option<SseMessage>, Utf8Error> {
        if !self.started {
            if self.buffer.len() < BYTE_ORDER_MARK.len()
                && BYTE_ORDER_MARK.starts_with(&self.buffer)
            {
                return Ok(None);
            }
            if self.buffer.starts_with(BYTE_ORDER_MARK) {
                self.buffer.drain(..BYTE_ORDER_MARK.len());
            }
            self.started = true;
        }
        // Lines are consumed by offset and drained once, so a message of many
        // lines does not shift the rest of the buffer once per line.
        let mut consumed = 0;
        let result = loop {
            if self.skip_line_feed {
                match self.buffer.get(consumed) {
                    None => break Ok(None),
                    Some(b'\n') => consumed += 1,
                    Some(_) => {}
                }
                self.skip_line_feed = false;
            }
            let from = consumed.max(self.scanned);
            let Some(length) = self.buffer[from..]
                .iter()
                .position(|byte| matches!(byte, b'\r' | b'\n'))
            else {
                self.scanned = self.buffer.len();
                break Ok(None);
            };
            let end = from + length;
            let line = std::str::from_utf8(&self.buffer[consumed..end]).map(str::to_owned);
            self.skip_line_feed = self.buffer[end] == b'\r';
            consumed = end + 1;
            self.scanned = consumed;
            match line {
                Err(error) => break Err(error),
                Ok(line) if line.is_empty() => {
                    if let Some(message) = self.dispatch() {
                        break Ok(Some(message));
                    }
                }
                Ok(line) => self.field(&line),
            }
        };
        self.buffer.drain(..consumed);
        self.scanned = self.scanned.saturating_sub(consumed);
        result
    }

    /// Records one field. A comment has an empty field name, so it is ignored
    /// with the unknown fields.
    fn field(&mut self, line: &str) {
        let (name, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match name {
            "event" => self.event = value.to_string(),
            "data" => {
                self.data.push_str(value);
                self.data.push('\n');
            }
            "id" if !value.contains('\0') => self.id = value.to_string(),
            "retry" if value.bytes().all(|byte| byte.is_ascii_digit()) => {
                if let Ok(millis) = value.parse() {
                    self.retry = Some(Duration::from_millis(millis));
                }
            }
            _ => {}
        }
    }

    /// Ends the message in progress; one that carried no `data:` is dropped.
    fn dispatch(&mut self) -> Option<SseMessage> {
        let event = std::mem::take(&mut self.event);
        let mut data = std::mem::take(&mut self.data);
        let retry = self.retry.take();
        data.pop()?;
        Some(SseMessage {
            event: if event.is_empty() {
                "message".to_string()
            } else {
                event
            },
            data,
            id: self.id.clone(),
            retry,
        })
    }
}

/// The messages of a byte stream. An unfinished message at the end of the
/// source is dropped, as the WHATWG rules say.
pub(crate) struct EventStream<S> {
    source: S,
    parser: EventParser,
}

impl<S> EventStream<S> {
    pub(crate) fn new(source: S) -> Self {
        Self {
            source,
            parser: EventParser::default(),
        }
    }

    /// Starts from the `id:` an earlier connection ended on, so messages that
    /// carry none still report it.
    pub(crate) fn with_last_event_id(mut self, id: String) -> Self {
        self.parser.id = id;
        self
    }
}

impl<S, B, E> Stream for EventStream<S>
where
    S: Stream<Item = Result<B, E>> + Unpin,
    B: AsRef<[u8]>,
{
    type Item = Result<SseMessage, EventStreamError<E>>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        loop {
            match self.parser.next_message() {
                Ok(Some(message)) => return Poll::Ready(Some(Ok(message))),
                Ok(None) => {}
                Err(error) => return Poll::Ready(Some(Err(EventStreamError::Utf8(error)))),
            }
            match self.source.poll_next_unpin(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(None) => return Poll::Ready(None),
                Poll::Ready(Some(Ok(chunk))) => self.parser.push(chunk.as_ref()),
                Poll::Ready(Some(Err(error))) => {
                    return Poll::Ready(Some(Err(EventStreamError::Transport(error))))
                }
            }
        }
    }
}

/// One dispatched SSE frame.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SseFrame {
    /// The `event:` name, `None` for the default `message` event.
    pub event: Option<String>,
    /// The `data:` lines joined with `\n`.
    pub data: String,
}

/// Follows the source with a blank line when it ends or fails, so the event in
/// flight is dispatched before the end or the error is reported.
struct Terminated<S> {
    source: S,
    deferred_error: Option<io::Error>,
    finished: bool,
}

impl<S: Stream<Item = io::Result<Bytes>> + Unpin> Stream for Terminated<S> {
    type Item = io::Result<Bytes>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if let Some(error) = self.deferred_error.take() {
            return Poll::Ready(Some(Err(error)));
        }
        if self.finished {
            return Poll::Ready(None);
        }
        match self.source.poll_next_unpin(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Some(Ok(chunk))) => Poll::Ready(Some(Ok(chunk))),
            Poll::Ready(Some(Err(error))) => {
                self.finished = true;
                self.deferred_error = Some(error);
                Poll::Ready(Some(Ok(Bytes::from_static(b"\n\n"))))
            }
            Poll::Ready(None) => {
                self.finished = true;
                Poll::Ready(Some(Ok(Bytes::from_static(b"\n\n"))))
            }
        }
    }
}

/// Frames read from an async byte source.
pub(crate) struct SseFrames<R: AsyncRead + Unpin> {
    events: EventStream<Terminated<ReaderStream<R>>>,
    queued: VecDeque<SseFrame>,
}

impl<R: AsyncRead + Unpin> SseFrames<R> {
    pub(crate) fn new(reader: R) -> Self {
        let source = Terminated {
            source: ReaderStream::new(reader),
            deferred_error: None,
            finished: false,
        };
        Self {
            events: EventStream::new(source),
            queued: VecDeque::new(),
        }
    }

    /// The next frame, or `None` once the source is exhausted.
    pub(crate) async fn next(&mut self) -> io::Result<Option<SseFrame>> {
        loop {
            if let Some(frame) = self.queued.pop_front() {
                return Ok(Some(frame));
            }
            let event = match self.events.next().await {
                None => return Ok(None),
                Some(Ok(event)) => event,
                Some(Err(EventStreamError::Transport(error))) => return Err(error),
                Some(Err(EventStreamError::Utf8(error))) => {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, error))
                }
            };
            let name = (event.event != "message").then_some(event.event);
            self.queued.extend(split_line_per_event(name, event.data));
        }
    }
}

/// See the module note: split only when the joined text is not JSON but every
/// line is.
fn split_line_per_event(event: Option<String>, data: String) -> Vec<SseFrame> {
    let lines: Vec<&str> = data
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let line_per_event = lines.len() > 1
        && serde_json::from_str::<serde::de::IgnoredAny>(&data).is_err()
        && lines.iter().all(|line| {
            *line == "[DONE]" || serde_json::from_str::<serde::de::IgnoredAny>(line).is_ok()
        });
    if !line_per_event {
        return vec![SseFrame { event, data }];
    }
    lines
        .into_iter()
        .enumerate()
        .map(|(index, line)| SseFrame {
            event: if index == 0 { event.clone() } else { None },
            data: line.to_string(),
        })
        .collect()
}

/// Every frame of a fully buffered body. Malformed framing ends the list.
pub(crate) fn frames_in_body(body: &str) -> Vec<SseFrame> {
    futures::executor::block_on(async {
        let mut frames = SseFrames::new(body.as_bytes());
        let mut out = Vec::new();
        while let Ok(Some(frame)) = frames.next().await {
            out.push(frame);
        }
        out
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::stream;

    fn data(body: &str) -> Vec<String> {
        frames_in_body(body)
            .into_iter()
            .map(|frame| frame.data)
            .collect()
    }

    /// The messages of `chunks`, each delivered as its own read.
    fn messages(chunks: &[&[u8]]) -> Vec<SseMessage> {
        let source = stream::iter(chunks.iter().map(|chunk| Ok::<_, io::Error>(*chunk)));
        futures::executor::block_on(EventStream::new(source).map(Result::unwrap).collect())
    }

    fn message(data: &str) -> SseMessage {
        SseMessage {
            event: "message".into(),
            data: data.into(),
            id: String::new(),
            retry: None,
        }
    }

    /// Every way to cut `body` into two reads, and one byte per read, yields
    /// `expected`.
    fn assert_any_split(body: &[u8], expected: &[SseMessage]) {
        for cut in 0..=body.len() {
            let reads = [&body[..cut], &body[cut..]];
            assert_eq!(messages(&reads), expected, "cut at byte {cut}");
        }
        let bytes: Vec<&[u8]> = body.chunks(1).collect();
        assert_eq!(messages(&bytes), expected, "one byte per read");
    }

    /// RUSTSEC-2026-0733: `eventsource-stream` sliced the mark at byte 1 and
    /// panicked.
    #[test]
    fn a_leading_byte_order_mark_is_dropped_at_any_split() {
        assert_any_split(b"\xEF\xBB\xBFdata: a\n\n", &[message("a")]);
    }

    #[test]
    fn only_the_first_byte_order_mark_is_dropped() {
        assert_any_split(
            "\u{feff}data: a\n\n\u{feff}data: b\n\ndata: \u{feff}c\n\n".as_bytes(),
            &[message("a"), message("\u{feff}c")],
        );
    }

    #[test]
    fn every_line_end_works_at_any_split() {
        for end in ["\n", "\r", "\r\n"] {
            let body = ["data: a", "data: b", "", "data: c", "", ""].join(end);
            assert_any_split(body.as_bytes(), &[message("a\nb"), message("c")]);
        }
        assert_any_split(b"data: a\r\n\ndata: b\n\r\n", &[message("a"), message("b")]);
    }

    #[test]
    fn multi_byte_characters_survive_any_split() {
        assert_any_split(
            "data: \u{e9}\u{20ac}\u{1f980}\n\n".as_bytes(),
            &[message("\u{e9}\u{20ac}\u{1f980}")],
        );
    }

    #[test]
    fn ids_persist_and_names_and_delays_do_not() {
        assert_any_split(
            b"event: tick\nid: 7\nretry: 250\ndata: a\n\ndata: b\n\nid\nretry: +5\ndata\n\n",
            &[
                SseMessage {
                    event: "tick".into(),
                    id: "7".into(),
                    retry: Some(Duration::from_millis(250)),
                    ..message("a")
                },
                SseMessage {
                    id: "7".into(),
                    ..message("b")
                },
                message(""),
            ],
        );
    }

    #[test]
    fn a_seeded_event_id_is_reported_until_the_server_sends_one() {
        let source = stream::iter([Ok::<_, io::Error>("data: a\n\nid: 2\ndata: b\n\n")]);
        let ids: Vec<String> = futures::executor::block_on(
            EventStream::new(source)
                .with_last_event_id("1".into())
                .map(|message| message.unwrap().id)
                .collect(),
        );
        assert_eq!(ids, ["1", "2"]);
    }

    #[test]
    fn a_message_without_data_or_its_blank_line_is_not_dispatched() {
        assert_any_split(b"event: ping\n\ndata: a", &[]);
    }

    #[test]
    fn a_line_that_is_not_utf8_is_an_error_after_the_messages_before_it() {
        let mut frames = SseFrames::new(&b"data: a\n\ndata: \xFF\n\n"[..]);
        futures::executor::block_on(async {
            assert_eq!(frames.next().await.unwrap().unwrap().data, "a");
            let error = frames.next().await.unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        });
    }

    #[test]
    fn data_with_and_without_a_space_is_one_frame() {
        assert_eq!(
            data("data: {\"a\":1}\n\ndata:{\"b\":2}\n\n"),
            ["{\"a\":1}", "{\"b\":2}"]
        );
    }

    #[test]
    fn a_json_payload_split_across_data_lines_stays_one_frame() {
        assert_eq!(data("data: {\"a\":\ndata: 1}\n\n"), ["{\"a\":\n1}"]);
    }

    #[test]
    fn consecutive_data_lines_without_blank_lines_split_per_line() {
        assert_eq!(
            data("data: {\"a\":1}\ndata: {\"b\":2}\ndata: [DONE]\n"),
            ["{\"a\":1}", "{\"b\":2}", "[DONE]"]
        );
    }

    #[test]
    fn crlf_comments_and_event_names_are_framed() {
        let frames =
            frames_in_body(": keepalive\r\nevent: error\r\ndata: x\r\n\r\ndata: y\r\n\r\n");
        assert_eq!(
            frames,
            [
                SseFrame {
                    event: Some("error".into()),
                    data: "x".into()
                },
                SseFrame {
                    event: None,
                    data: "y".into()
                }
            ]
        );
    }

    #[test]
    fn a_final_frame_without_a_blank_line_is_delivered() {
        assert_eq!(data("data: a\n\ndata: b"), ["a", "b"]);
        assert_eq!(data("data: a\n\ndata: b\n"), ["a", "b"]);
    }

    #[test]
    fn frames_split_across_reads_are_reassembled() {
        let chunks = ["da", "ta:{\"a\"", ":1}\n", "\ndata: [DONE]\n\n"]
            .map(|chunk| Ok::<_, io::Error>(Bytes::from_static(chunk.as_bytes())));
        let reader = tokio_util::io::StreamReader::new(stream::iter(chunks));
        let frames = futures::executor::block_on(async {
            let mut frames = SseFrames::new(reader);
            let mut out = Vec::new();
            while let Some(frame) = frames.next().await.unwrap() {
                out.push(frame.data);
            }
            out
        });
        assert_eq!(frames, ["{\"a\":1}", "[DONE]"]);
    }

    #[test]
    fn an_event_in_flight_is_delivered_before_a_read_error() {
        let chunks = vec![
            Ok(Bytes::from_static(b"data: {\"a\":1}\n")),
            Err(io::Error::new(io::ErrorKind::TimedOut, "timed out")),
        ];
        let reader = tokio_util::io::StreamReader::new(stream::iter(chunks));
        futures::executor::block_on(async {
            let mut frames = SseFrames::new(reader);
            let first = frames.next().await.unwrap().unwrap();
            assert_eq!(first.data, "{\"a\":1}");
            let error = frames.next().await.unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        });
    }
}
