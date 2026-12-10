
use super::{Address, actor::Closure, edit, system};
use circular_core::{ArrivalIndex, Boundary, Ceilings, RevisionEpochId};
use circular_plan::{ActorId, ScopeId, SystemActor};
use circular_protocol::declaration_payload::{self, CommandResult, Rejected};
use circular_protocol::rejection_code::RejectionReason;
use circular_runtime::{CapabilityRight, CapabilitySender};
use tokio::sync::{mpsc, oneshot};

mod sealed {
    pub trait Sealed {}
}
pub(crate) trait Kind: sealed::Sealed {
    type Hand: Clone;
    type Rights: Clone;
}
pub(crate) struct Edit;
pub(crate) struct Accepted;
pub(crate) struct Answer;
impl sealed::Sealed for Edit {}
impl sealed::Sealed for Accepted {}
impl sealed::Sealed for Answer {}
impl Kind for Edit {
    type Hand = EditHand;
    type Rights = ScopeId;
}
impl Kind for Accepted {
    type Hand = AcceptedHand;
    type Rights = ();
}
impl Kind for Answer {
    type Hand = Address<edit::EditMessage>;
    type Rights = ();
}

pub(crate) struct Capability<K: Kind> {
    hand: K::Hand,
    rights: K::Rights,
    sender: CapabilitySender,
}
impl<K: Kind> Clone for Capability<K> {
    fn clone(&self) -> Self {
        Self {
            hand: self.hand.clone(),
            rights: self.rights.clone(),
            sender: self.sender.clone(),
        }
    }
}

#[derive(Clone)]
pub(crate) enum EditHand {
    Session(Address<edit::EditMessage>),
    Member {
        address: Address<edit::EditMessage>,
        reply: Address,
    },
}
impl EditHand {
    fn address(&self) -> &Address<edit::EditMessage> {
        match self {
            Self::Session(address) | Self::Member { address, .. } => address,
        }
    }
}

pub(crate) struct MemberAnswer {
    pub(crate) question: Box<[u8]>,
    pub(crate) correlation: Option<ArrivalIndex>,
    pub(crate) result: CommandResult,
}

#[derive(Clone)]
pub(crate) enum EditAnswer {
    AcceptedEdit {
        metadata: circular_core::Value,
        header: Box<circular_store::RecordHeader<circular_store::ProductStore>>,
    },
    Command(CommandResult),
}

impl EditAnswer {
    pub(super) fn into_command(self) -> CommandResult {
        match self {
            Self::AcceptedEdit { metadata, .. } => {
                CommandResult::Accepted(declaration_payload::Accepted::Transition(metadata))
            }
            Self::Command(result) => result,
        }
    }
}

pub(super) enum Reply {
    Session(oneshot::Sender<EditAnswer>),
    Member(Address),
}

pub(crate) struct Root<K: Kind> {
    capability: Capability<K>,
}
impl Clone for Root<Edit> {
    fn clone(&self) -> Self {
        Self {
            capability: self.capability.clone(),
        }
    }
}
impl Root<Edit> {
    pub(super) fn new(hand: Address<edit::EditMessage>, scope: ScopeId) -> Self {
        Self {
            capability: Capability {
                hand: EditHand::Session(hand),
                rights: scope,
                sender: CapabilitySender::System(SystemActor::Edit),
            },
        }
    }

    pub(crate) fn session(&self, writer_scope: ScopeId) -> Option<Capability<Edit>> {
        self.capability
            .rights
            .is_ancestor_of(&writer_scope)
            .then(|| Capability {
                hand: EditHand::Session(self.capability.hand.address().clone()),
                rights: writer_scope.clone(),
                sender: CapabilitySender::Session { writer_scope },
            })
    }
    pub(crate) fn member(
        &self,
        actor: ActorId,
        scope: ScopeId,
        reply: Address,
    ) -> Option<Capability<Edit>> {
        self.capability
            .rights
            .is_ancestor_of(&scope)
            .then(|| Capability {
                hand: EditHand::Member {
                    address: self.capability.hand.address().clone(),
                    reply,
                },
                rights: scope,
                sender: CapabilitySender::Actor(actor),
            })
    }
}

pub(crate) struct Request {
    facts: edit::RequestFacts,
    reply: Reply,
}
impl Request {
    pub(super) fn into_parts(self) -> (edit::RequestFacts, Reply) {
        (self.facts, self.reply)
    }
}

#[cfg(test)]
pub(crate) struct PendingEdit(oneshot::Receiver<EditAnswer>);

#[cfg(test)]
impl PendingEdit {
    pub(crate) fn blocking_recv(self) -> Result<CommandResult, oneshot::error::RecvError> {
        self.0.blocking_recv().map(EditAnswer::into_command)
    }
}

impl Capability<Edit> {
    pub(crate) fn scope(&self) -> &ScopeId {
        &self.rights
    }
    #[cfg(test)]
    pub(crate) fn send(&self, body: Vec<u8>) -> Result<PendingEdit, Rejected> {
        let edit = declaration_payload::decode_edit(&body, Ceilings::for_boundary(Boundary::Wire))
            .map_err(|error| {
                let reason = RejectionReason::MalformedPayload;
                reason
                    .reject(circular_protocol::Partition::Declaration, reason.message())
                    .at(circular_actors::FailureDetail::payload(&error).to_value())
            })?;
        self.transition(body, edit::Action::Edit(edit))
            .map(PendingEdit)
    }
    pub(crate) fn transition(
        &self,
        body: Vec<u8>,
        action: edit::Action,
    ) -> Result<oneshot::Receiver<EditAnswer>, Rejected> {
        let reject = |reason: RejectionReason| reason.reject(action.partition(), reason.message());
        let EditHand::Session(hand) = &self.hand else {
            return Err(reject(RejectionReason::RoleInsufficient));
        };
        if let Some(reason) = hand.door().reason() {
            return Err(reject(reason.rejection()));
        }
        let (reply, answer) = oneshot::channel();
        let _ = hand.send(edit::EditMessage::Request(Request {
            facts: edit::RequestFacts {
                body,
                action,
                sender: self.sender.clone(),
                right: CapabilityRight::Edit {
                    scope: self.rights.clone(),
                },
            },
            reply: Reply::Session(reply),
        }));
        Ok(answer)
    }
    pub(crate) fn send_member(&self, body: Vec<u8>, question: Box<[u8]>) -> Result<(), Rejected> {
        let reject = |reason: RejectionReason| {
            reason.reject(circular_protocol::Partition::Declaration, reason.message())
        };
        let EditHand::Member { address, reply } = &self.hand else {
            return Err(reject(RejectionReason::RoleInsufficient));
        };
        if let Some(reason) = address.door().reason() {
            return Err(reject(reason.rejection()));
        }
        let mut decoded =
            declaration_payload::decode_edit(&body, Ceilings::for_boundary(Boundary::Wire))
                .map_err(|_| reject(RejectionReason::MalformedPayload))?;
        if decoded.commit_id.as_slice() != question.as_ref() {
            return Err(reject(RejectionReason::MalformedPayload));
        }
        decoded.commit_id = question.into_vec();
        let _ = address.send(edit::EditMessage::Request(Request {
            facts: edit::RequestFacts {
                body,
                action: edit::Action::Edit(decoded),
                sender: self.sender.clone(),
                right: CapabilityRight::Edit {
                    scope: self.rights.clone(),
                },
            },
            reply: Reply::Member(reply.clone()),
        }));
        Ok(())
    }

    pub(crate) fn read(
        &self,
        name: &str,
        args: circular_core::Value,
    ) -> oneshot::Receiver<Result<circular_core::Value, Rejected>> {
        let (reply, answer) = oneshot::channel();
        match &self.hand {
            EditHand::Member { address, .. } => {
                let _ = address.send(edit::EditMessage::Read {
                    name: name.to_owned(),
                    args,
                    scope: self.rights.clone(),
                    reply,
                });
            }
            EditHand::Session(_) => {
                let reason = RejectionReason::RoleInsufficient;
                let _ = reply.send(Err(
                    reason.reject(circular_protocol::Partition::Query, reason.message())
                ));
            }
        }
        answer
    }
    pub(crate) fn recall(&self, question: Box<[u8]>) {
        if let EditHand::Member { address, reply } = &self.hand {
            let _ = address.send(edit::EditMessage::Recall {
                question,
                reply: reply.clone(),
            });
        }
    }
}

#[derive(Clone)]
pub(crate) struct AcceptedHand {
    commands: mpsc::UnboundedSender<system::Command>,
    answers: Capability<Answer>,
    #[cfg(test)]
    edit_end: std::sync::Arc<edit::EditEnd>,
}
impl Capability<Accepted> {
    pub(super) fn new(
        commands: mpsc::UnboundedSender<system::Command>,
        answers: Capability<Answer>,
        #[cfg(test)] edit_end: std::sync::Arc<edit::EditEnd>,
    ) -> Self {
        Self {
            hand: AcceptedHand {
                commands,
                answers,
                #[cfg(test)]
                edit_end,
            },
            rights: (),
            sender: CapabilitySender::System(SystemActor::Edit),
        }
    }

    pub(crate) fn send(
        &self,
        revision: RevisionEpochId,
        material: Result<system::QuestionMaterial, String>,
    ) -> Result<oneshot::Receiver<()>, system::Stopped> {
        let (alive, answer) = oneshot::channel();
        let question = Question {
            revision,
            material,
            sender: self.sender.clone(),
            reply: QuestionReply {
                hand: self.hand.answers.clone(),
                alive,
            },
        };
        #[cfg(test)]
        if let Some(hold) = self.hand.edit_end.take_accepted_hold() {
            let _ = hold.send(HeldAccepted {
                question,
                commands: self.hand.commands.clone(),
            });
            return Ok(answer);
        }
        self.hand
            .commands
            .send(system::Command::Question(question))
            .map_err(|_| system::Stopped)?;
        Ok(answer)
    }
}

#[cfg(test)]
pub(crate) struct HeldAccepted {
    question: Question,
    commands: mpsc::UnboundedSender<system::Command>,
}
#[cfg(test)]
impl HeldAccepted {
    pub(crate) fn send_error(mut self, error: String) {
        self.question.material = Err(error);
        self.commands
            .send(system::Command::Question(self.question))
            .expect("System lives");
    }
}

pub(crate) struct Question {
    pub(super) revision: RevisionEpochId,
    pub(super) material: Result<system::QuestionMaterial, String>,
    pub(super) sender: CapabilitySender,
    pub(super) reply: QuestionReply,
}

pub(crate) struct QuestionReply {
    hand: Capability<Answer>,
    alive: oneshot::Sender<()>,
}
impl QuestionReply {
    pub(super) fn recorded(
        self,
        question: RevisionEpochId,
        correlation: ArrivalIndex,
        applied: Option<RevisionEpochId>,
    ) {
        let _receipt = self.hand.send(edit::Recorded {
            question,
            correlation,
            applied,
        });
        let _ = self.alive.send(());
    }
}

pub(crate) struct AnswerArrival {
    pub(super) recorded: edit::Recorded,
    pub(super) sender: CapabilitySender,
    pub(super) reply: oneshot::Sender<()>,
}
impl Capability<Answer> {
    pub(super) fn new(hand: Address<edit::EditMessage>) -> Self {
        Self {
            hand,
            rights: (),
            sender: CapabilitySender::System(SystemActor::Pipeline),
        }
    }

    pub(crate) fn send(&self, recorded: edit::Recorded) -> oneshot::Receiver<()> {
        let (reply, answer) = oneshot::channel();
        let _ = self.hand.send(edit::EditMessage::Answer(AnswerArrival {
            recorded,
            sender: self.sender.clone(),
            reply,
        }));
        answer
    }
}

pub(crate) struct EditDoor {
    address: Address<edit::EditMessage>,
    drained: oneshot::Receiver<edit::Drained>,
}
impl EditDoor {
    pub(super) fn new(
        address: Address<edit::EditMessage>,
        drained: oneshot::Receiver<edit::Drained>,
    ) -> Self {
        Self { address, drained }
    }
    pub(crate) fn close(&self) {
        self.address.door().close(Closure::Stop);
        let _ = self.address.send(edit::EditMessage::Drain);
    }
    pub(crate) fn blocking_drained(self) -> Result<edit::Drained, oneshot::error::RecvError> {
        self.drained.blocking_recv()
    }
}
