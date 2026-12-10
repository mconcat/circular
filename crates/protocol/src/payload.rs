
use crate::{
    CommandResult, CorrelationId, DeclarationDomain, EditRequest, Envelope, EstablishedSession,
    EventInjectionVerb, Hello, HelloAck, Injection, Kind, LedgerDomain, LedgerTransition,
    LedgerTransitionVerb, Lifecycle, LifecycleAccepted, LifecycleVerb, PositiveCredit,
    PositiveFrameCount, QueryPage, QueryRequest, QueryResult, QueryVerb, ReplayControlVerb,
    ResizeTerminal, SessionMechanicsVerb, Subscribe, SubscriptionEnded, SubscriptionFrame,
    SubscriptionTerminationDomain, SubscriptionVerb, TypeKeys,
};
use std::fmt;

pub trait ReplayControlPayload {
    fn verb(&self) -> ReplayControlVerb;
}

pub trait ExperimentalPayload {
    type Verb;

    fn verb(&self) -> Self::Verb;
}

pub trait SessionDomain {
    type ProtocolVersion;
    type FeatureMinor;
    type Scope;
    type SessionToken;
    type EstablishmentRejection;

    type Declaration: DeclarationDomain;
    type DeclarationAccepted;
    type DeclarationRejection;

    type QueryName;
    type QueryArguments;
    type PageLimit;
    type PageCursor;
    type QuerySince;
    type QueryAnchor;
    type QueryItem;
    type PageCut;
    type PageReached;
    type PageDiagnostic;
    type QueryRejection;

    type SubscriptionTarget;
    type Credit: PositiveFrameCount;
    type SubscriptionOpened;
    type SubscriptionRejection;
    type ConflationSlot;
    type FramePayload;
    type SubscriptionAnchor;
    type SubscriptionDiagnostic;
    type SubscriptionTermination: SubscriptionTerminationDomain;

    type InjectionMount;
    type InjectionActor;
    type InjectionPayload;
    type IdempotencyKey;
    type InjectionAccepted;
    type InjectionRejection;

    type Ledger: LedgerDomain;
    type TransitionAccepted;
    type TransitionRejection;

    type LifecycleRejection;

    type ReplayControl: ReplayControlPayload;
    type ExperimentalVerb;
    type Experimental: ExperimentalPayload<Verb = Self::ExperimentalVerb>;
}

pub type HelloOf<D> = Hello<
    <D as SessionDomain>::ProtocolVersion,
    <D as SessionDomain>::FeatureMinor,
    <D as SessionDomain>::Scope,
>;

pub type SubscriptionEndedOf<D> = SubscriptionEnded<
    <D as SessionDomain>::SubscriptionTermination,
    <D as SessionDomain>::SubscriptionAnchor,
    <D as SessionDomain>::SubscriptionDiagnostic,
>;

pub type QueryPageOf<D> = QueryPage<
    <D as SessionDomain>::QueryAnchor,
    <D as SessionDomain>::QueryItem,
    <D as SessionDomain>::PageCursor,
    <D as SessionDomain>::PageDiagnostic,
    <D as SessionDomain>::PageCut,
    <D as SessionDomain>::PageReached,
>;

pub type QueryRequestOf<D> = QueryRequest<
    <D as SessionDomain>::QueryName,
    <D as SessionDomain>::QueryArguments,
    <D as SessionDomain>::PageLimit,
    <D as SessionDomain>::PageCursor,
    <D as SessionDomain>::QuerySince,
>;

/// The closed accepted result carried by a lifecycle response.
pub type LifecycleAcceptedOf = LifecycleAccepted;

pub type EstablishedSessionOf<D> = EstablishedSession<
    <D as SessionDomain>::ProtocolVersion,
    <D as SessionDomain>::FeatureMinor,
    <D as SessionDomain>::Scope,
    <D as SessionDomain>::SessionToken,
>;

pub enum SessionPayload<D: SessionDomain> {
    Hello(HelloOf<D>),
    HelloAck(HelloAck<EstablishedSessionOf<D>, D::EstablishmentRejection>),
    Goodbye,
    Declaration(EditRequest<D::Declaration>),
    CommandResult(CommandResult<D::DeclarationAccepted, D::DeclarationRejection>),
    Query(QueryRequestOf<D>),
    QueryResult(QueryResult<QueryPageOf<D>, D::QueryRejection>),
    QueryClose,
    Subscribe(Subscribe<D::SubscriptionTarget>),
    SubscribeAck(CommandResult<D::SubscriptionOpened, D::SubscriptionRejection>),
    Credit(PositiveCredit<D::Credit>),
    Unsubscribe,
    Frame(SubscriptionFrame<D::ConflationSlot, D::FramePayload>),
    SubscriptionEnded(SubscriptionEndedOf<D>),
    Inject(Injection<D::InjectionMount, D::InjectionPayload, D::IdempotencyKey>),
    InjectAck(CommandResult<D::InjectionAccepted, D::InjectionRejection>),
    TypeKeys(TypeKeys<D::InjectionMount, D::InjectionPayload>),
    TypeKeysAck(CommandResult<D::InjectionAccepted, D::InjectionRejection>),
    ResizeTerminal(ResizeTerminal<D::InjectionActor>),
    ResizeTerminalAck(CommandResult<D::InjectionAccepted, D::InjectionRejection>),
    LedgerTransition(LedgerTransition<D::Ledger>),
    TransitionResult(CommandResult<D::TransitionAccepted, D::TransitionRejection>),
    ReplayControl(D::ReplayControl),
    Experimental(D::Experimental),
    Lifecycle(Lifecycle),
    LifecycleResult(CommandResult<LifecycleAcceptedOf, D::LifecycleRejection>),
}

impl<D: SessionDomain> SessionPayload<D> {
    #[must_use]
    pub fn kind(&self) -> Kind<D::ExperimentalVerb> {
        match self {
            Self::Hello(_) => Kind::SessionMechanics(SessionMechanicsVerb::Hello),
            Self::HelloAck(_) => Kind::SessionMechanics(SessionMechanicsVerb::HelloAck),
            Self::Goodbye => Kind::SessionMechanics(SessionMechanicsVerb::Goodbye),
            Self::Declaration(_) => Kind::Declaration(crate::DeclarationVerb::Edit),
            Self::CommandResult(_) => Kind::Declaration(crate::DeclarationVerb::CommandResult),
            Self::Query(_) => Kind::Query(QueryVerb::Query),
            Self::QueryResult(_) => Kind::Query(QueryVerb::QueryResult),
            Self::QueryClose => Kind::Query(QueryVerb::QueryClose),
            Self::Subscribe(_) => Kind::Subscription(SubscriptionVerb::Subscribe),
            Self::SubscribeAck(_) => Kind::Subscription(SubscriptionVerb::SubscribeAck),
            Self::Credit(_) => Kind::Subscription(SubscriptionVerb::Credit),
            Self::Unsubscribe => Kind::Subscription(SubscriptionVerb::Unsubscribe),
            Self::Frame(_) => Kind::Subscription(SubscriptionVerb::Frame),
            Self::SubscriptionEnded(_) => Kind::Subscription(SubscriptionVerb::SubscriptionEnded),
            Self::Inject(_) => Kind::EventInjection(EventInjectionVerb::Inject),
            Self::InjectAck(_) => Kind::EventInjection(EventInjectionVerb::InjectAck),
            Self::TypeKeys(_) => Kind::EventInjection(EventInjectionVerb::TypeKeys),
            Self::TypeKeysAck(_) => Kind::EventInjection(EventInjectionVerb::TypeKeysAck),
            Self::ResizeTerminal(_) => Kind::EventInjection(EventInjectionVerb::ResizeTerminal),
            Self::ResizeTerminalAck(_) => {
                Kind::EventInjection(EventInjectionVerb::ResizeTerminalAck)
            }
            Self::LedgerTransition(transition) => Kind::LedgerTransition(transition.verb()),
            Self::TransitionResult(_) => {
                Kind::LedgerTransition(LedgerTransitionVerb::TransitionResult)
            }
            Self::ReplayControl(payload) => Kind::ReplayControl(payload.verb()),
            Self::Experimental(payload) => Kind::Experimental(payload.verb()),
            Self::Lifecycle(control) => Kind::Lifecycle(control.verb()),
            Self::LifecycleResult(_) => Kind::Lifecycle(LifecycleVerb::LifecycleResult),
        }
    }

    #[must_use]
    pub fn into_envelope<C>(self, correlation: CorrelationId<C>) -> SessionEnvelope<C, D> {
        let kind = self.kind();
        Envelope::new(kind, correlation, self)
    }
}

impl<D: SessionDomain> fmt::Debug for SessionPayload<D> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Hello(_) => formatter.write_str("SessionPayload::Hello"),
            Self::HelloAck(_) => formatter.write_str("SessionPayload::HelloAck"),
            Self::Goodbye => formatter.write_str("SessionPayload::Goodbye"),
            Self::Declaration(_) => formatter.write_str("SessionPayload::Declaration(Edit)"),
            Self::CommandResult(_) => formatter.write_str("SessionPayload::CommandResult"),
            Self::Query(_) => formatter.write_str("SessionPayload::Query"),
            Self::QueryResult(_) => formatter.write_str("SessionPayload::QueryResult"),
            Self::QueryClose => formatter.write_str("SessionPayload::QueryClose"),
            Self::Subscribe(_) => formatter.write_str("SessionPayload::Subscribe"),
            Self::SubscribeAck(_) => formatter.write_str("SessionPayload::SubscribeAck"),
            Self::Credit(_) => formatter.write_str("SessionPayload::Credit"),
            Self::Unsubscribe => formatter.write_str("SessionPayload::Unsubscribe"),
            Self::Frame(_) => formatter.write_str("SessionPayload::Frame"),
            Self::SubscriptionEnded(_) => formatter.write_str("SessionPayload::SubscriptionEnded"),
            Self::Inject(_) => formatter.write_str("SessionPayload::Inject"),
            Self::InjectAck(_) => formatter.write_str("SessionPayload::InjectAck"),
            Self::TypeKeys(_) => formatter.write_str("SessionPayload::TypeKeys"),
            Self::TypeKeysAck(_) => formatter.write_str("SessionPayload::TypeKeysAck"),
            Self::ResizeTerminal(_) => formatter.write_str("SessionPayload::ResizeTerminal"),
            Self::ResizeTerminalAck(_) => formatter.write_str("SessionPayload::ResizeTerminalAck"),
            Self::LedgerTransition(transition) => write!(
                formatter,
                "SessionPayload::LedgerTransition({:?})",
                transition.verb()
            ),
            Self::TransitionResult(_) => formatter.write_str("SessionPayload::TransitionResult"),
            Self::ReplayControl(payload) => write!(
                formatter,
                "SessionPayload::ReplayControl({:?})",
                payload.verb()
            ),
            Self::Experimental(_) => formatter.write_str("SessionPayload::Experimental"),
            Self::Lifecycle(control) => {
                write!(formatter, "SessionPayload::Lifecycle({:?})", control.verb())
            }
            Self::LifecycleResult(_) => formatter.write_str("SessionPayload::LifecycleResult"),
        }
    }
}

pub type SessionEnvelope<C, D> =
    Envelope<C, SessionPayload<D>, <D as SessionDomain>::ExperimentalVerb>;
