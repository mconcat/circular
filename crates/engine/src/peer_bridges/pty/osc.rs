//! Streaming recognizer for OSC 0 and OSC 7501. Discard title and message text.
use super::WriteOrigin;
use circular_runtime::EffectFailure;

const PROGRAM: &[u8] = b"\x1b]7501;";
const AUTH: &[u8] = b"state=blocked:kind=auth";

#[derive(Clone, Copy)]
pub(crate) enum Report {
    Title,
    Idle { after_auth: bool, was_busy: bool },
    Error,
}
#[derive(Default)]
enum Scan {
    #[default]
    Text,
    Escape,
    Number,
    Field,
    Terminator,
}

#[derive(Default)]
pub(super) struct ProgramState {
    busy: bool,
    auth: bool,
    scan: Scan,
    prefix: Vec<u8>,
    title: bool,
}
impl ProgramState {
    pub(super) fn output(
        &mut self,
        bytes: &[u8],
        mut report: impl FnMut(Report) -> Result<(), EffectFailure>,
    ) -> Result<Option<(Vec<u8>, WriteOrigin)>, EffectFailure> {
        let mut reply = Vec::new();
        for &byte in bytes {
            match self.scan {
                Scan::Text if byte == 27 => self.scan = Scan::Escape,
                Scan::Escape if byte == b']' => {
                    self.prefix.clear();
                    self.scan = Scan::Number;
                }
                Scan::Escape if byte != 27 => self.scan = Scan::Text,
                Scan::Number if byte == b';' => {
                    self.title = self.prefix == b"0";
                    self.scan = if self.title || self.prefix == b"7501" {
                        Scan::Field
                    } else {
                        Scan::Text
                    };
                    self.prefix.clear();
                }
                Scan::Number if byte.is_ascii_digit() && self.prefix.len() < 4 => {
                    self.prefix.push(byte)
                }
                Scan::Number => self.scan = if byte == 27 { Scan::Escape } else { Scan::Text },
                Scan::Field if byte == 27 => self.scan = Scan::Terminator,
                Scan::Field if byte != 7 => {
                    if !self.title && self.prefix.len() <= AUTH.len() {
                        self.prefix.push(byte);
                    }
                }
                Scan::Field | Scan::Terminator if byte == 7 || byte == b'\\' => {
                    self.scan = Scan::Text;
                    if self.title {
                        report(Report::Title)?;
                        continue;
                    }
                    match self.prefix.split(|b| *b == b':').next().unwrap() {
                        b"?" => {
                            reply.extend_from_slice(PROGRAM);
                            reply.extend_from_slice(b"?\x1b\\");
                        }
                        b"state=idle" => {
                            report(Report::Idle {
                                after_auth: std::mem::take(&mut self.auth),
                                was_busy: std::mem::take(&mut self.busy),
                            })?;
                        }
                        state if state.starts_with(b"state=") => {
                            self.busy = matches!(state, b"state=working" | b"state=blocked");
                            self.auth = self.prefix == AUTH
                                || self
                                    .prefix
                                    .strip_prefix(AUTH)
                                    .is_some_and(|s| s.starts_with(b":"));
                            if state == b"state=error" {
                                report(Report::Error)?;
                            }
                        }
                        _ => {}
                    }
                }
                Scan::Terminator => self.scan = Scan::Text,
                _ => {}
            }
        }
        Ok((!reply.is_empty()).then_some((reply, WriteOrigin::Untracked)))
    }
}
