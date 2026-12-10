use super::{Events, WriteOrigin, osc::ProgramState};
use crate::harness_session::{HarnessSessionEvent, SessionResume};
use circular_core::Value;
use circular_runtime::EffectFailure;

pub(crate) fn uuid() -> Result<String, EffectFailure> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| super::invalid())?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Ok(format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15]
    ))
}

pub(crate) struct Program {
    pub(crate) id: Option<String>,
    fresh_id: Option<fn() -> Result<Option<String>, EffectFailure>>,
    resumed: Option<SessionResume>,
    startup: Vec<u8>,
    state: ProgramState,
}
impl Program {
    pub(crate) fn new(resume: Option<SessionResume>) -> Result<Self, EffectFailure> {
        let fresh_id = || uuid().map(Some);
        let id = match &resume {
            Some(id) => Some(id.clone()),
            None => fresh_id()?,
        };
        Ok(Self::with_id(id, resume, Some(fresh_id)))
    }

    /// The ID a session-creating protocol gave before the child starts; nothing to refuse.
    pub(crate) fn identified(id: String) -> Self {
        Self::with_id(Some(id), None, None)
    }
    /// No new-session ID is given to the child; its first hook announces one.
    pub(crate) fn announced(resume: Option<SessionResume>) -> Self {
        Self::with_id(resume.clone(), resume, Some(|| Ok(None)))
    }

    fn with_id(
        id: Option<String>,
        resume: Option<SessionResume>,
        fresh_id: Option<fn() -> Result<Option<String>, EffectFailure>>,
    ) -> Self {
        Self {
            id,
            fresh_id,
            resumed: resume,
            startup: Vec::new(),
            state: ProgramState::default(),
        }
    }
    pub(crate) fn resuming(&self) -> bool {
        self.resumed.is_some()
    }
    pub(crate) fn accepted(&mut self) {
        self.resumed = None;
        self.startup = Vec::new();
    }
    pub(crate) fn observe(
        &mut self,
        bytes: &[u8],
        mut report: impl FnMut(&Option<String>, super::Report) -> Result<(), EffectFailure>,
    ) -> Result<Option<(Vec<u8>, WriteOrigin)>, EffectFailure> {
        if self.resuming() {
            self.startup.extend_from_slice(bytes);
        }
        self.state.output(bytes, |fact| report(&self.id, fact))
    }
    pub(crate) fn eof(
        &mut self,
        events: &Events,
        refusal_texts: impl FnOnce(&str) -> Vec<String>,
    ) -> Result<bool, EffectFailure> {
        let Some(fresh_id) = self.fresh_id else {
            return Ok(false);
        };
        let refused = self.refused(events, refusal_texts)?;
        if refused {
            self.id = fresh_id()?;
        }
        Ok(refused)
    }
    pub(crate) fn refused(
        &mut self,
        events: &Events,
        refusal_texts: impl FnOnce(&str) -> Vec<String>,
    ) -> Result<bool, EffectFailure> {
        let Some(session) = self.resumed.take().filter(|session| {
            refusal_texts(session).iter().any(|refusal| {
                self.startup
                    .windows(refusal.len())
                    .any(|bytes| bytes == refusal.as_bytes())
            })
        }) else {
            return Ok(false);
        };
        self.startup = Vec::new();
        events
            .send(Ok(HarnessSessionEvent::from_value(
                Value::object([
                    ("kind", Value::string("resume_refused")),
                    ("session", Value::string(session)),
                ])
                .unwrap(),
            )
            .unwrap()))
            .map_err(|_| EffectFailure::TransportTerminal)?;
        self.state = ProgramState::default();
        Ok(true)
    }
}
