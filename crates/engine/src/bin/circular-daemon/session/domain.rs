//! The physical command codecs mapped to the existing semantic payload union.
use super::super::session_policy::{DaemonScope, SessionDecodeRejection, SessionPolicyError};
use circular_actors::FailureDetail;
use circular_core::{Boundary, Ceilings, Value};
use circular_protocol::{self as p, declaration_payload as w};
use std::convert::Infallible;
use std::num::NonZeroU64;

pub(super) struct Domain;
impl p::DeclarationDomain for Domain {
    type Scope = DaemonScope;
    type CommitId = Vec<u8>;
    type ExpectedRevision = w::ExpectedRevision;
    type AuthoringEnvironment = w::AuthoringEnvironment;
    type EditCommands = Vec<Value>;
}
impl p::LedgerDomain for Domain {
    type ApprovalItem = p::approval_payload::ApprovalDecisionItem;
    type ApprovalDecision = p::approval_payload::ApprovalDecisionValue;
    type ObservationControl = Value;
    type AgentHarness = p::agent_harness_payload::SetAgentHarness;
    type AgentTerminal = p::agent_terminal_payload::SetAgentTerminal;
}
pub(super) struct Termination;
impl p::SubscriptionTerminationDomain for Termination {
    type ResetFloorOrCursor = Vec<u8>;
    type StructureCursor = Vec<u8>;
    type AuthoringEnvironment = w::AuthoringEnvironment;
}
use crate::daemon::subscription::FrameCredits;
pub(super) struct Replay {
    pub verb: p::ReplayControlVerb,
    pub bytes: Vec<u8>,
}
impl p::ReplayControlPayload for Replay {
    fn verb(&self) -> p::ReplayControlVerb {
        self.verb
    }
}
pub(super) struct Experimental(Infallible);
impl p::ExperimentalPayload for Experimental {
    type Verb = Infallible;
    fn verb(&self) -> Infallible {
        self.0
    }
}
impl p::SessionDomain for Domain {
    type ProtocolVersion = u16;
    type FeatureMinor = u8;
    type Scope = DaemonScope;
    type SessionToken = p::SessionToken;
    type EstablishmentRejection = p::EstablishmentRejection<SessionPolicyError>;
    type Declaration = Self;
    type DeclarationAccepted = w::Accepted;
    type DeclarationRejection = w::Rejected;
    type QueryName = String;
    type QueryArguments = Value;
    type PageLimit = Option<NonZeroU64>;
    type PageCursor = Value;
    type QuerySince = p::replay_payload::LogCut;
    type QueryAnchor = Value;
    type QueryItem = Value;
    type PageCut = Value;
    type PageReached = Value;
    type PageDiagnostic = u32;
    type QueryRejection = w::Rejected;
    type SubscriptionTarget = p::subscription_payload::Subscribe;
    type Credit = FrameCredits;
    type SubscriptionOpened = w::Accepted;
    type SubscriptionRejection = w::Rejected;
    type ConflationSlot = Value;
    type FramePayload = Value;
    type SubscriptionAnchor = Vec<u8>;
    type SubscriptionDiagnostic = u32;
    type SubscriptionTermination = Termination;
    type InjectionActor = circular_plan::NamedActorId;
    type InjectionMount = w::PlanExportKey;
    type InjectionPayload = Value;
    type IdempotencyKey = Vec<u8>;
    type InjectionAccepted = w::Accepted;
    type InjectionRejection = w::Rejected;
    type Ledger = Self;
    type TransitionAccepted = w::Accepted;
    type TransitionRejection = w::Rejected;

    type LifecycleRejection = w::Rejected;
    type ReplayControl = Replay;
    type ExperimentalVerb = Infallible;
    type Experimental = Experimental;
}
pub(super) type Payload = p::SessionPayload<Domain>;
const C: Ceilings = Ceilings::for_boundary(Boundary::Wire);
fn edit(bytes: &[u8]) -> Result<p::EditRequest<Domain>, w::PayloadRejection> {
    let b = w::decode_edit(bytes, C)?;
    Ok(p::EditRequest {
        commit_id: b.commit_id,
        scope: DaemonScope::from_wire(b.scope)?,
        expected_revision: b.expected_revision,
        expected_environment: b.expected_environment,
        commands: b.commands,
    })
}

pub(super) fn decode(
    header: p::EnvelopeHeader,
    bytes: &[u8],
) -> Result<Payload, SessionDecodeRejection> {
    use p::StableVerb as V;
    Ok(match header.verb() {
        V::SessionMechanics(p::SessionMechanicsVerb::Hello) => Payload::Hello(
            super::super::session_policy::decode_owner_hello(header.protocol_version(), bytes)?,
        ),
        verb @ V::SessionMechanics(p::SessionMechanicsVerb::Goodbye) => {
            verb.open_absent_body(bytes)?;
            Payload::Goodbye
        }
        V::Declaration(p::DeclarationVerb::Edit) => Payload::Declaration(edit(bytes)?),
        V::Query(p::QueryVerb::Query) => {
            let q = w::decode_query(bytes, C)?;
            let page = match q.page {
                None => p::PageStep::First { limit: None },
                Some(page) => match page.cursor {
                    None => p::PageStep::First {
                        limit: Some(page.limit),
                    },
                    Some(cursor) => p::PageStep::Continue {
                        limit: Some(page.limit),
                        cursor,
                    },
                },
            };
            Payload::Query(
                p::QueryRequest::new(q.name, q.args, page, q.since)
                    .with_upto(q.upto)
                    .with_lens(q.lens),
            )
        }
        verb @ V::Query(p::QueryVerb::QueryClose) => {
            verb.open_absent_body(bytes)?;
            Payload::QueryClose
        }
        V::Subscription(p::SubscriptionVerb::Subscribe) => Payload::Subscribe(p::Subscribe::new(
            p::subscription_payload::decode_subscribe(bytes, C)?,
        )),
        V::Subscription(p::SubscriptionVerb::Credit) => Payload::Credit(
            p::PositiveCredit::try_new(FrameCredits(
                p::subscription_payload::decode_credit(bytes, C)?.frames,
            ))
            .map_err(|_| w::PayloadRejection::WrongCarrier { key: "frames" })?,
        ),
        verb @ V::Subscription(p::SubscriptionVerb::Unsubscribe) => {
            verb.open_absent_body(bytes)?;
            Payload::Unsubscribe
        }
        V::EventInjection(p::EventInjectionVerb::Inject) => {
            let i = w::decode_inject(bytes, C)?;
            Payload::Inject(p::Injection::new(i.mount, i.payload, i.idempotency))
        }
        V::EventInjection(p::EventInjectionVerb::TypeKeys) => {
            Payload::TypeKeys(w::decode_type_keys(bytes, C)?)
        }
        V::EventInjection(p::EventInjectionVerb::ResizeTerminal) => {
            let p::ResizeTerminal { actor, cols, rows } = w::decode_resize_terminal(bytes, C)?;
            let actor = circular_runtime::product_identity::named_actor_from_wire(&actor)
                .map_err(|_| w::PayloadRejection::WrongCarrier { key: "actor" })?;
            Payload::ResizeTerminal(p::ResizeTerminal { actor, cols, rows })
        }
        V::LedgerTransition(p::LedgerTransitionVerb::ApprovalDecide) => {
            let (item, decision) = p::approval_payload::decode_approval_decision(bytes, C)
                .map_err(|e| {
                    SessionDecodeRejection::Malformed(FailureDetail::approval_payload(&e))
                })?;
            Payload::LedgerTransition(p::LedgerTransition::ApprovalDecide { item, decision })
        }
        V::LedgerTransition(p::LedgerTransitionVerb::SetObservationControl) => {
            Payload::LedgerTransition(p::LedgerTransition::SetObservationControl {
                control: circular_core::decode(bytes, C).map_err(w::PayloadRejection::Codec)?,
            })
        }
        V::LedgerTransition(p::LedgerTransitionVerb::SetAgentHarness) => {
            Payload::LedgerTransition(p::LedgerTransition::SetAgentHarness {
                harness: p::agent_harness_payload::decode_set_agent_harness(bytes, C)?,
            })
        }
        V::LedgerTransition(p::LedgerTransitionVerb::SetAgentTerminal) => {
            Payload::LedgerTransition(p::LedgerTransition::SetAgentTerminal {
                terminal: p::agent_terminal_payload::decode_set_agent_terminal(bytes, C)?,
            })
        }
        V::LedgerTransition(
            verb @ (p::LedgerTransitionVerb::CreatePipeline
            | p::LedgerTransitionVerb::RetirePipeline),
        ) => {
            if circular_core::decode(bytes, C).map_err(w::PayloadRejection::Codec)? != Value::Null {
                return Err(w::PayloadRejection::ArmNotAdmitted.into());
            }
            Payload::LedgerTransition(if verb == p::LedgerTransitionVerb::CreatePipeline {
                p::LedgerTransition::CreatePipeline
            } else {
                p::LedgerTransition::RetirePipeline
            })
        }
        V::LedgerTransition(p::LedgerTransitionVerb::RenamePipeline) => {
            let value = circular_core::decode(bytes, C).map_err(w::PayloadRejection::Codec)?;
            let name = crate::kernel::edit::Action::rename(value)?;
            Payload::LedgerTransition(p::LedgerTransition::RenamePipeline { name })
        }
        V::Lifecycle(p::LifecycleVerb::Resume) => {
            Payload::Lifecycle(p::lifecycle_payload::decode_resume(bytes, C).map_err(|e| {
                SessionDecodeRejection::Malformed(FailureDetail::lifecycle_payload(&e))
            })?)
        }
        V::Lifecycle(p::LifecycleVerb::Pause) => {
            Payload::Lifecycle(p::lifecycle_payload::decode_pause(bytes, C).map_err(|e| {
                SessionDecodeRejection::Malformed(FailureDetail::lifecycle_payload(&e))
            })?)
        }
        V::ReplayControl(verb) if verb != p::ReplayControlVerb::ReplayResult => {
            Payload::ReplayControl(Replay {
                verb,
                bytes: bytes.to_vec(),
            })
        }
        _ => return Err(w::PayloadRejection::ArmNotAdmitted.into()),
    })
}

