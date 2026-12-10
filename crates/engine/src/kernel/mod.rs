
pub(crate) mod actor;
pub(crate) mod assemble;
pub(crate) mod capability;
pub(crate) mod column;
pub(crate) mod edit;
pub(crate) mod effect;
pub(crate) mod harness;
pub(crate) mod inlet;
pub(crate) mod outlet;
pub(crate) mod peer;
pub(crate) mod record;
pub(crate) mod share;
pub(crate) mod snapshot;
pub(crate) mod source;
pub(crate) mod system;
pub(crate) mod turn;
pub(crate) mod worker;

use circular_actors::ProductPayload;
use circular_plan::{ActorId, EdgeId, PortId};
use circular_store::{OperationId, StreamId};

pub(crate) type ProductEvent = circular_core::Event<StreamId, ActorId, ProductPayload, OperationId>;

pub(crate) struct Address<M = Message> {
    sender: tokio::sync::mpsc::UnboundedSender<M>,
    door: std::sync::Arc<actor::Door>,
    #[cfg(test)]
    before_delivery: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
}

impl<M> Clone for Address<M> {
    fn clone(&self) -> Self {
        Self {
            sender: self.sender.clone(),
            door: self.door.clone(),
            #[cfg(test)]
            before_delivery: self.before_delivery.clone(),
        }
    }
}

impl<M> std::fmt::Debug for Address<M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.sender.fmt(f)
    }
}

impl<M> Address<M> {
    pub(crate) fn channel() -> (Self, tokio::sync::mpsc::UnboundedReceiver<M>) {
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        (
            Self {
                sender,
                door: Default::default(),
                #[cfg(test)]
                before_delivery: None,
            },
            receiver,
        )
    }

    pub(crate) fn same_channel(&self, other: &Self) -> bool {
        self.sender.same_channel(&other.sender)
    }

    pub(crate) fn door(&self) -> &std::sync::Arc<actor::Door> {
        &self.door
    }

    /// Send without interpreting the message; failed sends return ownership.
    pub(crate) fn send(&self, message: M) -> Result<(), M> {
        self.sender.send(message).map_err(|refused| refused.0)
    }

    /// The sender can wait for transport closure while waiting for wire credit.
    pub(crate) async fn closed(&self) {
        self.sender.closed().await;
    }
}

impl Address<Message> {
    pub(crate) fn type_keys(&self, bytes: Vec<u8>, reply: crate::harness_session::KeyReply) {
        if let Err(Message::TypeKeys(_, reply)) = self.send(Message::TypeKeys(bytes, reply)) {
            let reason = self.door().reason().map_or(
                circular_protocol::rejection_code::RejectionReason::EndedBeforeAnswering,
                actor::Closure::rejection,
            );
            reply.answer(Err(reason));
        }
    }

    /// The endpoint has a shutdown intent; its journal identity can stand again.
    pub(crate) fn stopped(&self) -> bool {
        self.door.reason() == Some(actor::Closure::Stop)
    }

    pub(crate) fn stop(&self) -> Result<(), Message> {
        if !self.sender.is_closed() {
            self.door.close(actor::Closure::Stop);
        }
        self.send(Message::Control(Control::Stop))
    }

    pub(crate) fn retire(&self) -> Result<(), Message> {
        if !self.sender.is_closed() {
            self.door.close(actor::Closure::Retire);
        }
        self.send(Message::Control(Control::Retire))
    }

    pub(crate) fn deliver(&self, delivery: Delivery) -> Result<(), Box<Delivery>> {
        #[cfg(test)]
        if let Some(before) = &self.before_delivery {
            before();
        }
        self.sender
            .send(Message::Deliver(delivery))
            .map_err(|refused| match refused.0 {
                Message::Deliver(delivery) => Box::new(delivery),
                _ => panic!("the refused message is the delivery sent"),
            })
    }
}

pub(crate) enum Message {
    Deliver(Delivery),
    Inject(actor::Injection),
    Inlets(Box<share::Share>),
    Share(Box<share::Share>, Option<Box<actor::Incarnation>>),
    Settled(Box<circular_runtime::EffectOutcome<circular_runtime::EffectId>>),
    MemberAnswer(capability::MemberAnswer),
    ApprovalUnavailable(String),
    Refused(Box<source::Refused>),
    Fell(crate::activation_detail::RegistrationFailure),
    CellStood(Box<system::CellStood>),
    Depths(crate::wake::WakeReply<Vec<inlet::EdgeDepth>>),
    Wire(
        inlet::WireQuestion,
        crate::wake::WakeReply<Result<Option<share::InletWire>, &'static str>>,
    ),
    SessionSignal(crate::harness_session::SignalSender),
    TypeKeys(Vec<u8>, crate::harness_session::KeyReply),
    ResizeTerminal {
        cols: u64,
        rows: u64,
        reply: crate::harness_session::KeyReply,
    },
    Control(Control),
    LatestReceived(crate::wake::WakeReply<inlet::LatestReceived>),
}

pub(crate) struct Delivery {
    pub(crate) edge: EdgeId,
    pub(crate) inlet: PortId,
    pub(crate) event: ProductEvent,
    /// Same-journal wire emission: the producer submitted this body before sending.
    /// Lifecycle inputs and external injections never construct a Delivery.
    pub(crate) encoded: circular_core::EncodedPayload,
    pub(crate) result: circular_runtime::EnvelopeResult,
    pub(crate) credit: Option<tokio::sync::OwnedSemaphorePermit>,
}

pub(crate) enum Control {
    Retire,
    Stop,
    Pause { force: bool },
    Resume,
    Harness {
        harness: circular_runtime::AgentHarnessName,
        executor: Option<crate::execution_profile::HarnessBinding>,
    },
    Terminal {
        terminal: circular_runtime::AgentTerminalName,
        binding: Option<crate::harness_session::TerminalBinding>,
    },
    /// Re-evaluate held harness waits after `harness_path` or an in-place binary update
    /// without interrupting active sessions or healthy peer bindings.
    ReleaseHarnessWaits,
}
