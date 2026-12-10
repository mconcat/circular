//! Credit-delivered current root observations, with a retained initial prefix.
use super::*;
use crate::daemon::pipeline_roots::{Mark, Roots};
use std::collections::VecDeque;
pub(crate) struct Feed {
    reader: Roots,
    /// Per site, in the order the sites were added: the mark this feed last built a row from,
    /// and that row. A site added after the feed opened is owed once as a live row.
    /// Session-local delivery memory, not a second execution authority.
    built: Vec<(Mark, Value)>,
    /// Roots whose built row is still owed: the initial rows, then changed ones.
    retained: VecDeque<usize>,
    live: VecDeque<usize>,
    delivered: u64,
    completed: bool,
}
impl Feed {
    /// Build again only the roots whose published mark moved; a rebuilt row that
    /// differs from the built one is owed once, however often it moved meanwhile.
    fn refresh(&mut self) -> Result<(), String> {
        for (index, mark) in self.reader.marks().into_iter().enumerate() {
            let Some((built_mark, built_row)) = self.built.get_mut(index) else {
                let row = mark.row()?;
                self.built.push((mark, row));
                self.live.push_back(index);
                continue;
            };
            if mark.same(built_mark) {
                continue;
            }
            let row = mark.row()?;
            *built_mark = mark;
            if row != *built_row {
                *built_row = row;
                if !self.retained.contains(&index) && !self.live.contains(&index) {
                    self.live.push_back(index);
                }
            }
        }
        Ok(())
    }
    fn pending(&self) -> u64 {
        (self.retained.len() + self.live.len()) as u64
    }
}
pub(crate) fn open(
    open: &circular_protocol::subscription_payload::Subscribe,
    correlation: u32,
    reader: &Roots,
    live: &mut Option<Subscription>,
) -> CommandResult {
    if open.args != Value::Null || open.lens.is_some() {
        return malformed("pipeline.roots takes Null args and no lens".into());
    }
    let built = reader
        .marks()
        .into_iter()
        .map(|mark| mark.row().map(|row| (mark, row)))
        .collect::<Result<Vec<_>, _>>();
    let built = match built {
        Ok(built) => built,
        Err(reason) => {
            return CommandResult::Rejected(
                RejectionReason::Unresolved.reject(Partition::Subscription, reason),
            );
        }
    };
    *live = Some(Subscription {
        source: SubscriptionSource::PipelineRoots {
            feed: Feed {
                reader: reader.clone(),
                retained: (0..built.len()).collect(),
                built,
                live: VecDeque::new(),
                delivered: 0,
                completed: false,
            },
        },
        flow: credit_flow(0),
        correlation,
        lens: None,
        diagnostics: Default::default(),
    });
    CommandResult::Accepted(Accepted::Nothing)
}
pub(super) fn pump(
    stream: &mut impl LocalByteStream<Error = std::io::Error>,
    feed: &mut Feed,
    flow: &mut FlowFsm,
    correlation: u32,
) -> Result<PumpResult, SessionIoError> {
    loop {
        if flow.credit().0 == 0 {
            return Ok(PumpResult::Open {
                pending: feed.pending(),
            });
        }
        if feed.refresh().is_err() {
            return withdraw_subscription(
                stream,
                flow,
                correlation,
                RejectionReason::Unresolved,
                None,
            );
        }
        let frame = if let Some(&index) = feed.retained.front() {
            SubscriptionFrame::Credit {
                origin: FrameOrigin::Retained,
                payload: feed.built[index].1.clone(),
                pending_after: feed.pending() - 1,
            }
        } else if !feed.completed {
            SubscriptionFrame::RetentionComplete {
                delivered: feed.delivered,
                anchor: Value::Null,
            }
        } else if let Some(&index) = feed.live.front() {
            SubscriptionFrame::Credit {
                origin: FrameOrigin::Live,
                payload: feed.built[index].1.clone(),
                pending_after: feed.pending() - 1,
            }
        } else {
            return Ok(PumpResult::Open { pending: 0 });
        };
        match write_subscription_frame_at(stream, correlation, &frame, flow, feed.delivered) {
            Ok(false) => {
                return Ok(PumpResult::Open {
                    pending: feed.pending(),
                });
            }
            Err(FrameFailure::Rejected(reason)) => {
                return withdraw_subscription(stream, flow, correlation, reason, None);
            }
            Err(FrameFailure::Transport(error)) => return Err(error),
            Err(FrameFailure::Closed) => return Ok(PumpResult::Ended),
            Ok(true) => {}
        }
        match frame {
            SubscriptionFrame::Credit { origin, .. } => {
                if origin == FrameOrigin::Retained {
                    feed.retained.pop_front();
                } else {
                    feed.live.pop_front();
                }
                feed.delivered += 1;
            }
            SubscriptionFrame::RetentionComplete { .. } => feed.completed = true,
            _ => unreachable!(),
        }
    }
}
