//! A connection's local shutdown receiver remains runnable while its synchronous
//! request handler waits on a member or storage. It owns only this socket.
use circular_transport::OwnerLocalStream;
use tokio::sync::{oneshot, watch};

pub(super) struct Guard {
    output: super::Output,
    finished: Option<oneshot::Sender<()>>,
    receiver: Option<std::thread::JoinHandle<()>>,
}

impl Guard {
    pub(super) fn stand(
        stream: &OwnerLocalStream,
        mut shutdown: watch::Receiver<bool>,
        output: super::Output,
    ) -> std::io::Result<Self> {
        let stream = stream.try_clone().map_err(std::io::Error::other)?;
        let runtime = tokio::runtime::Builder::new_current_thread().build()?;
        let (finished, completion) = oneshot::channel();
        let diagnostics = output.clone();
        let receiver = std::thread::Builder::new()
            .name("session-shutdown".to_owned())
            .spawn(move || {
                runtime.block_on(async move {
                    tokio::select! {
                        _ = shutdown.wait_for(|requested| *requested) => {
                            if let Err(error) = stream.shutdown() {
                                diagnostics.send(format!("circular-daemon: session shutdown failed: {error}"));
                            }
                        }
                        _ = completion => {}
                    }
                });
            })?;
        Ok(Self {
            output,
            finished: Some(finished),
            receiver: Some(receiver),
        })
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        drop(self.finished.take());
        if let Some(receiver) = self.receiver.take()
            && receiver.join().is_err()
        {
            self.output
                .send("circular-daemon: session shutdown receiver panicked".into());
        }
    }
}
