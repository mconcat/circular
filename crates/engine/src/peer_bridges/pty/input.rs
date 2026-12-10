//! Input coordinates at the PTY master and at hook acceptance.
use super::Events;
use crate::harness_session::HarnessSessionEvent;
use circular_runtime::EffectFailure;
use std::collections::VecDeque;

/// Submission provenance and the last key batch wholly consumed by it.
/// A batch with bytes after its submit key is not wholly consumed.
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) struct Submission {
    pub(crate) key: Option<u64>,
    pub(crate) turn: Option<u64>,
    pub(crate) keys_through: Option<u64>,
    /// A window submit ends at its key. A bridge submit takes window edits through its write.
    pub(crate) window_through: Option<u64>,
}
#[derive(Default)]
struct WindowLine {
    written: u64,
    cleared: u64,
}
impl WindowLine {
    fn update(
        &mut self,
        events: &Events,
        change: impl FnOnce(&mut Self),
    ) -> Result<(), EffectFailure> {
        let before = self.written > self.cleared;
        change(self);
        let dirty = self.written > self.cleared;
        if before != dirty {
            events
                .send(Ok(HarnessSessionEvent::input_line(dirty)))
                .map_err(|_| EffectFailure::TransportTerminal)?;
        }
        Ok(())
    }
}
fn report_len(bytes: &[u8]) -> Option<usize> {
    let body = bytes.strip_prefix(b"\x1b[")?;
    match body {
        [b'I' | b'O', ..] => Some(3),
        [b'M', _, _, _, ..] => Some(6),
        [b'<', rest @ ..] => {
            let end = rest
                .iter()
                .position(|b| !b.is_ascii_digit() && *b != b';')?;
            let mut fields = rest[..end].split(|b| *b == b';');
            (matches!(rest[end], b'M' | b'm')
                && (0..3).all(|_| fields.next().is_some_and(|field| !field.is_empty()))
                && fields.next().is_none())
            .then_some(4 + end)
        }
        _ => None,
    }
}
#[derive(Default)]
struct TerminalInput {
    paste: bool,
    marker_bytes: usize,
}
impl TerminalInput {
    /// Bracketed paste can span key batches. Its literal CR and LF bytes edit the draft.
    fn submission(&mut self, bytes: &[u8], submit: &[u8]) -> bool {
        let last = bytes[bytes.len() - 1];
        let marker = if self.paste {
            b"\x1b[201~"
        } else {
            b"\x1b[200~"
        };
        if last == marker[self.marker_bytes] {
            self.marker_bytes += 1;
            if self.marker_bytes == marker.len() {
                self.paste = !self.paste;
                self.marker_bytes = 0;
            }
        } else {
            self.marker_bytes = usize::from(last == marker[0]);
        }
        !self.paste && (matches!(last, b'\r' | b'\n') || bytes.ends_with(submit))
    }

    /// Count editable bytes and report every submit at its edit and raw byte offsets.
    fn edits(
        &mut self,
        bytes: &[u8],
        previous: usize,
        written: usize,
        submit: &[u8],
        mut on_submit: impl FnMut(usize, usize),
    ) -> usize {
        let mut count = 0;
        let mut start = 0;
        let mut pos = 0;
        while pos < written {
            if let Some(length) = report_len(&bytes[pos..]) {
                pos += length;
                start = pos;
            } else {
                pos += 1;
                if pos > previous {
                    count += 1;
                    if self.submission(&bytes[start..pos], submit) {
                        on_submit(count, pos);
                    }
                }
            }
        }
        count
    }
}
#[derive(Clone, Copy)]
pub(crate) enum WriteOrigin {
    Keys(u64),
    Window,
    Turn(u64),
    /// An interrupt requested by the bridge.
    Interrupt,
    Untracked,
}

pub(crate) enum WriteFact {
    InterruptWritten,
}

/// What a hook took: the input that opened a turn, or the input that answered a prompt.
pub(crate) enum SubmissionUse {
    Turn,
    Answer,
}

#[derive(Clone, Copy)]
pub(crate) struct Boundary {
    submitted_through: u64,
    pub(crate) written_keys: Option<u64>,
    pub(crate) window_through: u64,
}
#[derive(Default)]
pub(crate) struct InputState {
    consumed: Option<u64>,
    written_keys: Option<u64>,
    window: WindowLine,
    terminal: TerminalInput,
    submitted: u64,
    submissions: VecDeque<(u64, Submission)>,
    /// The written graph turn that ended before a hook opened it.
    pub(crate) ended_unstarted: Option<u64>,
}
impl InputState {
    pub(crate) fn end_unstarted(&mut self) -> Option<u64> {
        let turn = self
            .submissions
            .iter()
            .find_map(|(_, submission)| submission.turn)?;
        if self.is_late_start(Some(turn)) {
            return None;
        }
        self.ended_unstarted = Some(turn);
        Some(turn)
    }
    pub(crate) fn is_late_start(&self, turn: Option<u64>) -> bool {
        turn.is_some() && turn == self.ended_unstarted
    }
    pub(crate) fn clear_ended_unstarted(&mut self) {
        if !self
            .submissions
            .iter()
            .any(|(_, s)| self.is_late_start(s.turn))
        {
            self.ended_unstarted = None;
        }
    }
    pub(crate) fn boundary(&self) -> Boundary {
        Boundary {
            submitted_through: self.submitted,
            written_keys: self.written_keys,
            window_through: self.window.written,
        }
    }
    pub(crate) fn claim_submission(
        &mut self,
        boundary: Boundary,
        usage: SubmissionUse,
    ) -> Submission {
        match usage {
            SubmissionUse::Turn => {
                if self
                    .submissions
                    .front()
                    .is_some_and(|(sequence, _)| *sequence <= boundary.submitted_through)
                {
                    return self.submissions.pop_front().expect("eligible submission").1;
                }
                Submission::default()
            }
            SubmissionUse::Answer => {
                let mut answer = Submission::default();
                self.submissions.retain(|(sequence, submission)| {
                    if *sequence <= boundary.submitted_through && submission.turn.is_none() {
                        answer = *submission;
                        false
                    } else {
                        true
                    }
                });
                answer
            }
        }
    }
    pub(crate) fn is_clear(&self, boundary: Boundary) -> bool {
        boundary.written_keys <= self.consumed && boundary.window_through <= self.window.cleared
    }
    pub(crate) fn send(
        &mut self,
        event: Result<HarnessSessionEvent, EffectFailure>,
        clear_through: Option<u64>,
        events: &Events,
    ) -> Result<(), EffectFailure> {
        if let Ok(event) = &event {
            self.consumed = self.consumed.max(event.keys_through());
            if event.kind() == "session_started" {
                self.submissions.retain(|(_, s)| {
                    s.turn.is_some()
                        || s.key > event.keys_through()
                        || s.window_through > clear_through
                });
            }
        }
        events
            .send(event)
            .map_err(|_| EffectFailure::TransportTerminal)?;
        if let Some(through) = clear_through {
            self.window
                .update(events, |line| line.cleared = line.cleared.max(through))?;
        }
        Ok(())
    }
    pub(super) fn written(
        &mut self,
        bytes: &[u8],
        previous: usize,
        written: usize,
        origin: WriteOrigin,
        submit: &[u8],
        events: &Events,
    ) -> Result<Option<WriteFact>, EffectFailure> {
        let mut enqueue = |submission: Submission| {
            if let Some(ended) = self.ended_unstarted.take() {
                self.submissions.retain(|(_, s)| s.turn != Some(ended));
            }
            self.submitted += 1;
            self.submissions.push_back((self.submitted, submission));
        };
        match origin {
            WriteOrigin::Window => {
                let count = self
                    .terminal
                    .edits(bytes, previous, written, submit, |offset, _| {
                        enqueue(Submission {
                            key: None,
                            turn: None,
                            keys_through: self.written_keys,
                            window_through: Some(self.window.written + offset as u64),
                        });
                    });
                self.window
                    .update(events, |line| line.written += count as u64)?;
            }
            WriteOrigin::Keys(reference) => {
                self.terminal
                    .edits(bytes, previous, written, submit, |_, end| {
                        enqueue(Submission {
                            key: Some(reference),
                            turn: None,
                            keys_through: if end == bytes.len() {
                                Some(reference)
                            } else {
                                self.written_keys
                            },
                            window_through: Some(self.window.written),
                        });
                    });
            }
            _ => {}
        }
        if written == bytes.len() {
            match origin {
                WriteOrigin::Keys(reference) => self.written_keys = Some(reference),
                WriteOrigin::Turn(reference) => enqueue(Submission {
                    key: None,
                    turn: Some(reference),
                    keys_through: self.written_keys,
                    window_through: Some(self.window.written),
                }),
                WriteOrigin::Interrupt => return Ok(Some(WriteFact::InterruptWritten)),
                WriteOrigin::Window | WriteOrigin::Untracked => {}
            }
        }
        Ok(None)
    }
}

