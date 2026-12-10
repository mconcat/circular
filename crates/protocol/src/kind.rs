
circular_core::closed_table! {
    #[derive(Ord, PartialOrd)]
    pub enum Partition {
        SessionMechanics => "SessionMechanics",
        Declaration => "Declaration",
        Query => "Query",
        Subscription => "Subscription",
        EventInjection => "EventInjection",
        LedgerTransition => "LedgerTransition",
        ReplayControl => "ReplayControl",
        Experimental => "Experimental",
        Lifecycle => "Lifecycle",
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum SessionMechanicsVerb {
    Hello,
    HelloAck,
    Goodbye,
}

impl SessionMechanicsVerb {
    pub const ALL: [Self; 3] = [Self::Hello, Self::HelloAck, Self::Goodbye];
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DeclarationVerb {
    Edit,
    UpsertActor,
    RetireActor,
    UpsertEdge,
    RetireEdge,
    UpsertScope,
    RetireScope,
    MoveToScope,
    UpsertExportMount,
    RetireExportMount,
    UpsertAnnotation,
    RetireAnnotation,
    SetPresentation,
    SetFlags,
    UpsertTemplate,
    RetireTemplate,
    CommandResult,
}

impl DeclarationVerb {
    pub const ALL: [Self; 17] = [
        Self::Edit,
        Self::UpsertActor,
        Self::RetireActor,
        Self::UpsertEdge,
        Self::RetireEdge,
        Self::UpsertScope,
        Self::RetireScope,
        Self::MoveToScope,
        Self::UpsertExportMount,
        Self::RetireExportMount,
        Self::UpsertAnnotation,
        Self::RetireAnnotation,
        Self::SetPresentation,
        Self::SetFlags,
        Self::UpsertTemplate,
        Self::RetireTemplate,
        Self::CommandResult,
    ];

    #[must_use]
    pub const fn is_content(self) -> bool {
        match self {
            Self::UpsertActor
            | Self::RetireActor
            | Self::UpsertEdge
            | Self::RetireEdge
            | Self::UpsertScope
            | Self::RetireScope
            | Self::MoveToScope
            | Self::UpsertExportMount
            | Self::RetireExportMount
            | Self::UpsertAnnotation
            | Self::RetireAnnotation
            | Self::SetPresentation
            | Self::SetFlags
            | Self::UpsertTemplate
            | Self::RetireTemplate => true,
            Self::Edit | Self::CommandResult => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum QueryVerb {
    Query,
    QueryResult,
    QueryClose,
}

impl QueryVerb {
    pub const ALL: [Self; 3] = [Self::Query, Self::QueryResult, Self::QueryClose];
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum SubscriptionVerb {
    Subscribe,
    SubscribeAck,
    Credit,
    Unsubscribe,
    Frame,
    SubscriptionEnded,
}

impl SubscriptionVerb {
    pub const ALL: [Self; 6] = [
        Self::Subscribe,
        Self::SubscribeAck,
        Self::Credit,
        Self::Unsubscribe,
        Self::Frame,
        Self::SubscriptionEnded,
    ];
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum EventInjectionVerb {
    Inject,
    InjectAck,
    TypeKeys,
    TypeKeysAck,
    ResizeTerminal,
    ResizeTerminalAck,
}

impl EventInjectionVerb {
    pub const ALL: [Self; 6] = [
        Self::Inject,
        Self::InjectAck,
        Self::TypeKeys,
        Self::TypeKeysAck,
        Self::ResizeTerminal,
        Self::ResizeTerminalAck,
    ];
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum LedgerTransitionVerb {
    ApprovalDecide,
    SetObservationControl,
    TransitionResult,
    SetAgentHarness,
    CreatePipeline,
    RenamePipeline,
    RetirePipeline,
    /// Terminal binding in the daemon settings document; no journal record.
    SetAgentTerminal,
}

impl LedgerTransitionVerb {
    pub const ALL: [Self; 8] = [
        Self::ApprovalDecide,
        Self::SetObservationControl,
        Self::TransitionResult,
        Self::SetAgentHarness,
        Self::CreatePipeline,
        Self::RenamePipeline,
        Self::RetirePipeline,
        Self::SetAgentTerminal,
    ];
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ReplayControlVerb {
    ReplayStart,
    ReplayRewind,
    ReplayEnd,
    ReplayResult,
}

impl ReplayControlVerb {
    pub const ALL: [Self; 4] = [
        Self::ReplayStart,
        Self::ReplayRewind,
        Self::ReplayEnd,
        Self::ReplayResult,
    ];
}

/// A stable, owner-local lifecycle partition for the standing product run.
///
/// These verbs do not mutate authoring and are deliberately distinct from
/// observation control and replay lenses.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum LifecycleVerb {
    Resume,
    Pause,
    LifecycleResult,
}

impl LifecycleVerb {
    /// Canonical append-only verb order.
    pub const ALL: [Self; 3] = [Self::Resume, Self::Pause, Self::LifecycleResult];
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Kind<X> {
    SessionMechanics(SessionMechanicsVerb),
    Declaration(DeclarationVerb),
    Query(QueryVerb),
    Subscription(SubscriptionVerb),
    EventInjection(EventInjectionVerb),
    LedgerTransition(LedgerTransitionVerb),
    ReplayControl(ReplayControlVerb),
    Experimental(X),
    Lifecycle(LifecycleVerb),
}

pub const STABLE_VERB_COUNT: usize = SessionMechanicsVerb::ALL.len()
    + DeclarationVerb::ALL.len()
    + QueryVerb::ALL.len()
    + SubscriptionVerb::ALL.len()
    + EventInjectionVerb::ALL.len()
    + LedgerTransitionVerb::ALL.len()
    + ReplayControlVerb::ALL.len()
    + LifecycleVerb::ALL.len();

impl<X> Kind<X> {
    #[must_use]
    pub const fn partition(&self) -> Partition {
        match self {
            Self::SessionMechanics(_) => Partition::SessionMechanics,
            Self::Declaration(_) => Partition::Declaration,
            Self::Query(_) => Partition::Query,
            Self::Subscription(_) => Partition::Subscription,
            Self::EventInjection(_) => Partition::EventInjection,
            Self::LedgerTransition(_) => Partition::LedgerTransition,
            Self::ReplayControl(_) => Partition::ReplayControl,
            Self::Experimental(_) => Partition::Experimental,
            Self::Lifecycle(_) => Partition::Lifecycle,
        }
    }
}
