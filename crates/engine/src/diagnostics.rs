//! Execution diagnostics have a send-only hand; only the output thread writes.
//!
//! A root's output is that root's own `diagnostics.log` in its runtime directory. It
//! stands when the root assembly knows the root's ProjectId ([`Diagnostics::stand`]), and
//! every line from that root then carries the ProjectId. Lines sent before then wait in the
//! output thread in arrival order. If that file does not open, the root's boot is refused
//! and its lines go to the daemon's stderr with the same ProjectId head. A root refused
//! before it learns its identity hands its waiting lines to the daemon's stderr at drain,
//! without a head.
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{self, Sender};

/// The root's diagnostics file, inside that root's runtime directory.
pub const DIAGNOSTICS_LOG: &str = "diagnostics.log";

#[derive(Debug)]
enum Message {
    Line(String),
    /// The root's file, or none when it did not open, and its ProjectId as lowercase hex.
    Stand(Option<std::fs::File>, Arc<str>),
    Drain(Sender<Result<(), Arc<io::Error>>>),
}

#[derive(Clone, Debug)]
pub struct Diagnostics {
    sender: Sender<Message>,
}

impl Diagnostics {
    pub(crate) fn send(&self, line: String) {
        self.sender
            .send(Message::Line(line))
            .expect("live diagnostic receiver");
    }

    /// The root assembly stands its output once it knows its ProjectId. A file that does
    /// not open is the caller's boot refusal: the root's lines, those that waited and those
    /// after, then go to the daemon's stderr with the same ProjectId head.
    pub(crate) fn stand(&self, runtime_directory: &Path, pipeline: &str) -> io::Result<()> {
        let (file, opened) = match std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(runtime_directory.join(DIAGNOSTICS_LOG))
        {
            Ok(file) => (Some(file), Ok(())),
            Err(error) => (None, Err(error)),
        };
        self.sender
            .send(Message::Stand(file, pipeline.into()))
            .expect("live diagnostic receiver");
        opened
    }
}

/// Test assemblies only. Product assembly always hands down the caller-owned output.
#[cfg(any(test, feature = "test-support"))]
impl Default for Diagnostics {
    fn default() -> Self {
        DiagnosticOutput::spawn(Sink::Stderr)
            .expect("diagnostic output thread")
            .sender()
    }
}

/// Where the output thread writes now.
#[derive(Debug)]
enum Sink {
    /// The root does not know its identity yet; lines wait in arrival order.
    Waiting(Vec<String>),
    /// The root knows its identity; each line carries its ProjectId. Lines go to the root's
    /// own file, or to the daemon's stderr when that file did not open (a refused boot).
    Root(Option<std::fs::File>, Arc<str>),
    /// The daemon's stderr: a root refused before it learned its identity, and test
    /// assemblies.
    Stderr,
}

impl Sink {
    fn write(&mut self, line: String) -> io::Result<()> {
        match self {
            Self::Waiting(pending) => {
                pending.push(line);
                Ok(())
            }
            Self::Root(file, pipeline) => {
                let line = format!("pipeline {pipeline}: {line}\n");
                match file {
                    Some(file) => file.write_all(line.as_bytes()),
                    None => io::stderr().write_all(line.as_bytes()),
                }
            }
            Self::Stderr => writeln!(io::stderr(), "{line}"),
        }
    }

    /// Move to `next`, writing the lines that waited for it in their arrival order.
    fn replace(&mut self, next: Self, failure: &mut Option<Arc<io::Error>>) {
        if let Self::Waiting(pending) = std::mem::replace(self, next) {
            for line in pending {
                retain(failure, self.write(line));
            }
        }
    }
}

/// Attempt every line, retaining the first write failure.
fn retain(failure: &mut Option<Arc<io::Error>>, result: io::Result<()>) {
    if let Err(error) = result {
        failure.get_or_insert_with(|| Arc::new(error));
    }
}

/// Root assembly's drain hand. Producers own the output lifetime independently:
/// dropping this owner never closes their senders or joins their output thread.
#[derive(Debug)]
pub(crate) struct DiagnosticOutput {
    sender: Sender<Message>,
}

impl DiagnosticOutput {
    /// A root's output. It writes nowhere until that root stands it or the owner drains.
    pub(crate) fn start() -> io::Result<Self> {
        Self::spawn(Sink::Waiting(Vec::new()))
    }

    fn spawn(mut sink: Sink) -> io::Result<Self> {
        let (sender, receiver) = mpsc::channel();
        std::thread::Builder::new()
            .name("circular-root-diagnostics".into())
            .spawn(move || {
                let mut failure = None;
                while let Ok(message) = receiver.recv() {
                    match message {
                        Message::Line(line) => retain(&mut failure, sink.write(line)),
                        Message::Stand(file, pipeline) => {
                            sink.replace(Sink::Root(file, pipeline), &mut failure);
                        }
                        Message::Drain(reply) => {
                            if matches!(sink, Sink::Waiting(_)) {
                                sink.replace(Sink::Stderr, &mut failure);
                            }
                            let _ = reply.send(failure.clone().map_or(Ok(()), Err));
                        }
                    }
                }
            })?;
        Ok(Self { sender })
    }

    pub(crate) fn sender(&self) -> Diagnostics {
        Diagnostics {
            sender: self.sender.clone(),
        }
    }

    /// Wait only for the queued prefix through this marker. Producers can keep
    /// sending afterward, including recorder diagnostics after shutdown receipts.
    pub(crate) fn drain(&self) -> Result<(), Arc<io::Error>> {
        let (reply, answer) = mpsc::channel();
        self.sender
            .send(Message::Drain(reply))
            .expect("live diagnostic receiver");
        answer.recv().expect("diagnostic drain reply")
    }
}

/// One child process's stderr, labelled with whose child it is. Each line goes to
/// the root output on this collector's own thread, apart from any protocol stdout loop.
#[derive(Clone, Debug)]
pub struct StderrCollector {
    output: Diagnostics,
    owner: Arc<str>,
}

impl StderrCollector {
    pub(crate) fn new(output: Diagnostics, owner: impl Into<Arc<str>>) -> Self {
        Self {
            output,
            owner: owner.into(),
        }
    }

    /// Drain `stderr` until EOF. Bytes that are not UTF-8 are kept lossily rather than
    /// stopping the drain; a child whose stderr is no longer read would block on it.
    pub(crate) fn collect(
        &self,
        stderr: impl io::Read + Send + 'static,
    ) -> io::Result<std::thread::JoinHandle<()>> {
        let collector = self.clone();
        std::thread::Builder::new()
            .name("child-stderr".into())
            .spawn(move || {
                let mut stderr = io::BufReader::new(stderr);
                let mut line = Vec::new();
                loop {
                    line.clear();
                    match stderr.read_until(b'\n', &mut line) {
                        Ok(0) => return,
                        Ok(_) => {
                            let text = String::from_utf8_lossy(&line);
                            collector.output.send(format!(
                                "{}: {}",
                                collector.owner,
                                text.trim_end_matches(['\n', '\r'])
                            ));
                        }
                        Err(error) => {
                            collector
                                .output
                                .send(format!("{}: read failed: {error}", collector.owner));
                            return;
                        }
                    }
                }
            })
    }
}

#[cfg(test)]
impl Drop for DiagnosticOutput {
    fn drop(&mut self) {
        self.drain().expect("test diagnostic output failed");
    }
}
