//! A session effect's terminal and its subscriber-local screen handoffs.
use std::{
    num::NonZeroU16,
    sync::{Arc, Mutex},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TerminalSize {
    pub rows: NonZeroU16,
    pub cols: NonZeroU16,
}
impl TerminalSize {
    pub(crate) fn from_cells(cols: u64, rows: u64) -> Self {
        Self {
            rows: NonZeroU16::new(rows.clamp(5, 200) as u16).unwrap(),
            cols: NonZeroU16::new(cols.clamp(20, 500) as u16).unwrap(),
        }
    }
}
impl Default for TerminalSize {
    fn default() -> Self {
        Self {
            rows: NonZeroU16::new(24).unwrap(),
            cols: NonZeroU16::new(80).unwrap(),
        }
    }
}

pub struct SignalFragment {
    pub size: TerminalSize,
    pub bytes: Vec<u8>,
}
#[derive(Clone, Copy)]
pub enum SignalEnd {
    Gone,
}
#[derive(Default)]
struct Handoff {
    pending: Option<SignalFragment>,
    end: Option<SignalEnd>,
    closed: bool,
    owner_wake: Option<Arc<crate::wake::Wake>>,
}
pub struct SignalSender {
    handoff: Arc<Mutex<Handoff>>,
    wake: Arc<crate::wake::Wake>,
}
pub struct SignalReceiver {
    handoff: Arc<Mutex<Handoff>>,
}
impl Drop for SignalSender {
    fn drop(&mut self) {
        self.handoff.lock().unwrap().end = Some(SignalEnd::Gone);
        self.wake.notify();
    }
}
impl SignalReceiver {
    pub fn receive(&mut self) -> Option<SignalFragment> {
        self.handoff.lock().unwrap().pending.take()
    }
    pub fn ended(&self) -> Option<SignalEnd> {
        self.handoff.lock().unwrap().end
    }
    pub fn pending(&self) -> bool {
        self.handoff.lock().unwrap().pending.is_some()
    }
}
impl Drop for SignalReceiver {
    fn drop(&mut self) {
        let mut handoff = self.handoff.lock().unwrap();
        handoff.closed = true;
        handoff.pending = None;
        let wake = handoff.owner_wake.take();
        drop(handoff);
        if let Some(wake) = wake {
            wake.notify();
        }
    }
}
pub fn signal_channel(wake: Arc<crate::wake::Wake>) -> (SignalSender, SignalReceiver) {
    let handoff = Arc::new(Mutex::new(Handoff::default()));
    (
        SignalSender {
            handoff: handoff.clone(),
            wake,
        },
        SignalReceiver { handoff },
    )
}

struct Subscriber {
    sender: SignalSender,
    delivered: Option<vt100::Screen>,
    offered: Option<vt100::Screen>,
}
impl Subscriber {
    fn publish(&mut self, screen: &vt100::Screen, size: TerminalSize) -> bool {
        let mut handoff = self.sender.handoff.lock().unwrap();
        if handoff.closed {
            return false;
        }
        if handoff.pending.is_none() && self.offered.is_some() {
            self.delivered = self.offered.take();
        }
        let bytes = match &self.delivered {
            None => screen.state_formatted(),
            Some(previous) if previous.size() != screen.size() => {
                screen.contents_formatted() + &screen.input_mode_diff(previous)
            }
            Some(previous) => screen.state_diff(previous),
        }
        .into_bytes();
        handoff.pending = Some(SignalFragment { size, bytes });
        self.offered = Some(screen.clone());
        drop(handoff);
        self.sender.wake.notify();
        true
    }
}

pub(crate) struct TerminalScreen {
    parser: vt100::Parser,
    size: TerminalSize,
    subscribers: Vec<Subscriber>,
}
impl TerminalScreen {
    pub(crate) fn new(size: TerminalSize) -> Self {
        Self {
            parser: vt100::Parser::new(size.rows, size.cols, 0),
            size,
            subscribers: Vec::new(),
        }
    }
    pub(crate) fn process(&mut self, bytes: &[u8]) {
        self.parser.process(bytes);
        self.publish();
    }
    pub(crate) fn subscribe(&mut self, sender: SignalSender, wake: Arc<crate::wake::Wake>) {
        self.remove_closed();
        sender.handoff.lock().unwrap().owner_wake = Some(wake);
        let mut subscriber = Subscriber {
            sender,
            delivered: None,
            offered: None,
        };
        if subscriber.publish(self.parser.screen(), self.size) {
            self.subscribers.push(subscriber);
        }
    }
    pub(crate) fn remove_closed(&mut self) {
        self.subscribers
            .retain(|subscriber| !subscriber.sender.handoff.lock().unwrap().closed);
    }
    pub(crate) fn resize(&mut self, size: TerminalSize) {
        if self.size == size {
            return;
        }
        self.parser.set_size(size.rows, size.cols);
        self.size = size;
        self.publish();
    }
    fn publish(&mut self) {
        self.subscribers
            .retain_mut(|subscriber| subscriber.publish(self.parser.screen(), self.size));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receive(receiver: &mut SignalReceiver, parser: &mut vt100::Parser) -> String {
        let fragment = receiver.receive().expect("a screen handoff");
        parser.set_size(fragment.size.rows, fragment.size.cols);
        parser.process(&fragment.bytes);
        parser.screen().contents()
    }

    #[test]
    fn unconsumed_diffs_follow_the_quiet_screen_and_resize_repaints() {
        let wake = Arc::new(crate::wake::Wake::new().unwrap());
        let mut terminal = TerminalScreen::new(TerminalSize::default());
        terminal.process(b"before subscription");
        let (sender, mut receiver) = signal_channel(wake.clone());
        terminal.subscribe(sender, wake);
        let mut viewer = vt100::Parser::new(24.try_into().unwrap(), 80.try_into().unwrap(), 0);
        assert_eq!(receive(&mut receiver, &mut viewer), "before subscription");
        terminal.process(b"\x1b[HA");
        terminal.process(b"\x1b[1;2HB");
        terminal.process(b"\x1b[1;3HC");
        assert_eq!(receive(&mut receiver, &mut viewer), "ABCore subscription");
        terminal.process(b"\x1b[?1000h");
        receive(&mut receiver, &mut viewer);
        assert_eq!(
            viewer.screen().mouse_protocol_mode(),
            vt100::MouseProtocolMode::PressRelease
        );
        terminal.process(b"\x1b[?1000l\x1b[2J\x1b[Hpending before resize");
        terminal.resize(TerminalSize {
            rows: NonZeroU16::new(5).unwrap(),
            cols: NonZeroU16::new(20).unwrap(),
        });
        terminal.process(b"\x1b[2J\x1b[Hnew grid");
        assert_eq!(receive(&mut receiver, &mut viewer), "new grid");
        assert_eq!(
            viewer.screen().size(),
            (5.try_into().unwrap(), 20.try_into().unwrap())
        );
        assert_eq!(
            viewer.screen().mouse_protocol_mode(),
            vt100::MouseProtocolMode::None
        );
        assert!(receiver.ended().is_none());
    }

    #[test]
    fn mid_sequence_and_alternate_subscribers_receive_renderable_screens() {
        let wake = Arc::new(crate::wake::Wake::new().unwrap());
        let mut terminal = TerminalScreen::new(TerminalSize::default());
        terminal.process(b"main:\x1b[3");
        let (sender, mut receiver) = signal_channel(wake.clone());
        terminal.subscribe(sender, wake.clone());
        let mut viewer = vt100::Parser::new(24.try_into().unwrap(), 80.try_into().unwrap(), 0);
        assert_eq!(receive(&mut receiver, &mut viewer), "main:");
        terminal.process(b"1m\xed");
        assert_eq!(receive(&mut receiver, &mut viewer), "main:");
        terminal.process(b"\x95\x9c\xea\xb8\x80 e\xcc\x81");
        assert_eq!(receive(&mut receiver, &mut viewer), "main:한글 e\u{301}");
        assert_eq!(
            viewer.screen().cell(0, 5).unwrap().fgcolor(),
            vt100::Color::Idx(1)
        );
        terminal.process(b"\x1b[?1049h\x1b[2J\x1b[Halternate");
        let (sender, mut alternate) = signal_channel(wake.clone());
        terminal.subscribe(sender, wake);
        let mut viewer = vt100::Parser::new(24.try_into().unwrap(), 80.try_into().unwrap(), 0);
        assert_eq!(receive(&mut alternate, &mut viewer), "alternate");
        terminal.process(b"\x1b[?1049l");
        assert_eq!(receive(&mut alternate, &mut viewer), "main:한글 e\u{301}");
    }
}
