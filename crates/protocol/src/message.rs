
use crate::{DeclarationVerb, LedgerTransitionVerb};
use std::fmt;

pub trait DeclarationDomain {
    type Scope;
    type CommitId;
    type ExpectedRevision;
    type AuthoringEnvironment;
    type EditCommands;
}

pub trait DeclarationContentDomain {
    type ScopeDeclaration;
    type ActorId;
    type ActorDecl;
    type EdgeId;
    type EdgeAttrs;
    type ScopeSeg;
    type ExportName;
    type ExportMount;
    type AnnotationId;
    type Annotation;
    type PresentationOwner;
    type Presentation;
    type Flags;
    type TemplateName;
    type TemplateCommands;
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EditRequest<D: DeclarationDomain> {
    pub commit_id: D::CommitId,
    pub scope: D::Scope,
    pub expected_revision: Option<D::ExpectedRevision>,
    pub expected_environment: D::AuthoringEnvironment,
    pub commands: D::EditCommands,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DeclarationContentCommand<D: DeclarationContentDomain> {
    UpsertActor {
        id: D::ActorId,
        declaration: D::ActorDecl,
    },
    RetireActor {
        id: D::ActorId,
    },
    UpsertEdge {
        id: D::EdgeId,
        attributes: D::EdgeAttrs,
    },
    RetireEdge {
        id: D::EdgeId,
    },
    UpsertScope {
        segment: D::ScopeSeg,
        declaration: D::ScopeDeclaration,
    },
    RetireScope {
        segment: D::ScopeSeg,
    },
    MoveToScope {
        actors: Vec<D::ActorId>,
        target: D::ScopeSeg,
    },
    UpsertExportMount {
        name: D::ExportName,
        mount: D::ExportMount,
    },
    RetireExportMount {
        name: D::ExportName,
    },
    UpsertAnnotation {
        id: D::AnnotationId,
        annotation: D::Annotation,
    },
    RetireAnnotation {
        id: D::AnnotationId,
    },
    SetPresentation {
        owner: D::PresentationOwner,
        presentation: D::Presentation,
    },
    SetFlags {
        actor: D::ActorId,
        flags: D::Flags,
    },
    UpsertTemplate {
        name: D::TemplateName,
        commands: D::TemplateCommands,
    },
    RetireTemplate {
        name: D::TemplateName,
    },
}

impl<D: DeclarationContentDomain> DeclarationContentCommand<D> {
    #[must_use]
    pub const fn verb(&self) -> DeclarationVerb {
        match self {
            Self::UpsertActor { .. } => DeclarationVerb::UpsertActor,
            Self::RetireActor { .. } => DeclarationVerb::RetireActor,
            Self::UpsertEdge { .. } => DeclarationVerb::UpsertEdge,
            Self::RetireEdge { .. } => DeclarationVerb::RetireEdge,
            Self::UpsertScope { .. } => DeclarationVerb::UpsertScope,
            Self::RetireScope { .. } => DeclarationVerb::RetireScope,
            Self::MoveToScope { .. } => DeclarationVerb::MoveToScope,
            Self::UpsertExportMount { .. } => DeclarationVerb::UpsertExportMount,
            Self::RetireExportMount { .. } => DeclarationVerb::RetireExportMount,
            Self::UpsertAnnotation { .. } => DeclarationVerb::UpsertAnnotation,
            Self::RetireAnnotation { .. } => DeclarationVerb::RetireAnnotation,
            Self::SetPresentation { .. } => DeclarationVerb::SetPresentation,
            Self::SetFlags { .. } => DeclarationVerb::SetFlags,
            Self::UpsertTemplate { .. } => DeclarationVerb::UpsertTemplate,
            Self::RetireTemplate { .. } => DeclarationVerb::RetireTemplate,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CommandResult<A, R> {
    Accepted(A),
    Rejected(R),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TypeKeys<M, V> {
    pub mount: M,
    pub payload: V,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResizeTerminal<A> {
    pub actor: A,
    pub cols: u64,
    pub rows: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Injection<M, V, K> {
    mount: M,
    payload: V,
    idempotency: K,
}

impl<M, V, K> Injection<M, V, K> {
    #[must_use]
    pub const fn new(mount: M, payload: V, idempotency: K) -> Self {
        Self {
            mount,
            payload,
            idempotency,
        }
    }

    #[must_use]
    pub const fn mount(&self) -> &M {
        &self.mount
    }

    #[must_use]
    pub const fn payload(&self) -> &V {
        &self.payload
    }

    #[must_use]
    pub const fn idempotency(&self) -> &K {
        &self.idempotency
    }
}

pub trait LedgerDomain {
    type ApprovalItem;
    type ApprovalDecision;
    type ObservationControl;
    type AgentHarness;
    type AgentTerminal;
}

circular_core::closed_table! {
    /// Manual interruption mode and its wire tag.
    #[derive(Default)]
    pub enum PauseMode: i64 {
        #[default]
        Pause = 1,
        ForcePause = 2,
    }
}

/// A lifecycle request for the single standing product run.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Lifecycle {
    /// Resume the pipeline served by this state directory.
    Resume,
    /// Pause the pipeline served by this state directory.
    Pause { mode: Option<PauseMode> },
}

impl Lifecycle {
    /// The payload determines its own stable verb.
    #[must_use]
    pub const fn verb(&self) -> crate::LifecycleVerb {
        match self {
            Self::Resume => crate::LifecycleVerb::Resume,
            Self::Pause { .. } => crate::LifecycleVerb::Pause,
        }
    }
}

circular_core::closed_table! {
    /// Accepted lifecycle transition of the standing pipeline.
    pub enum LifecycleAccepted: i64 {
        Resumed = 1,
        Paused = 2,
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LedgerTransition<D: LedgerDomain> {
    ApprovalDecide {
        item: D::ApprovalItem,
        decision: D::ApprovalDecision,
    },
    SetObservationControl {
        control: D::ObservationControl,
    },
    SetAgentHarness {
        harness: D::AgentHarness,
    },
    CreatePipeline,
    RenamePipeline {
        name: Option<String>,
    },
    RetirePipeline,
    SetAgentTerminal {
        terminal: D::AgentTerminal,
    },
}

impl<D: LedgerDomain> LedgerTransition<D> {
    #[must_use]
    pub const fn verb(&self) -> LedgerTransitionVerb {
        match self {
            Self::ApprovalDecide { .. } => LedgerTransitionVerb::ApprovalDecide,
            Self::SetObservationControl { .. } => LedgerTransitionVerb::SetObservationControl,
            Self::SetAgentHarness { .. } => LedgerTransitionVerb::SetAgentHarness,
            Self::CreatePipeline => LedgerTransitionVerb::CreatePipeline,
            Self::RenamePipeline { .. } => LedgerTransitionVerb::RenamePipeline,
            Self::RetirePipeline => LedgerTransitionVerb::RetirePipeline,
            Self::SetAgentTerminal { .. } => LedgerTransitionVerb::SetAgentTerminal,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Anchor<T, L> {
    Topology(T),
    LogUpperBound(L),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Cursor<A, D, P> {
    anchor: A,
    domain: D,
    position: P,
}

impl<A, D, P> Cursor<A, D, P> {
    #[must_use]
    pub const fn new(anchor: A, domain: D, position: P) -> Self {
        Self {
            anchor,
            domain,
            position,
        }
    }

    #[must_use]
    pub const fn anchor(&self) -> &A {
        &self.anchor
    }

    #[must_use]
    pub const fn domain(&self) -> &D {
        &self.domain
    }

    #[must_use]
    pub const fn position(&self) -> &P {
        &self.position
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PageStep<L, C> {
    First { limit: L },
    Continue { limit: L, cursor: C },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PageEnd<C, D> {
    More { next: C },
    Complete,
    Diagnostic { code: D },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueryRequest<N, A, L, C, K> {
    name: N,
    arguments: A,
    page: PageStep<L, C>,
    since: Option<K>,
    upto: Option<K>,
    lens: Option<u32>,
}

impl<N, A, L, C, K> QueryRequest<N, A, L, C, K> {
    #[must_use]
    pub const fn new(name: N, arguments: A, page: PageStep<L, C>, since: Option<K>) -> Self {
        Self {
            name,
            arguments,
            page,
            since,
            upto: None,
            lens: None,
        }
    }

    #[must_use]
    pub fn with_upto(mut self, upto: Option<K>) -> Self {
        self.upto = upto;
        self
    }

    #[must_use]
    pub fn with_lens(mut self, lens: Option<u32>) -> Self {
        self.lens = lens;
        self
    }

    #[must_use]
    pub const fn name(&self) -> &N {
        &self.name
    }

    #[must_use]
    pub const fn arguments(&self) -> &A {
        &self.arguments
    }

    #[must_use]
    pub const fn page(&self) -> &PageStep<L, C> {
        &self.page
    }

    #[must_use]
    pub const fn since(&self) -> Option<&K> {
        self.since.as_ref()
    }

    #[must_use]
    pub const fn upto(&self) -> Option<&K> {
        self.upto.as_ref()
    }

    #[must_use]
    pub const fn lens(&self) -> Option<u32> {
        self.lens
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueryPage<A, I, C, D, K, R> {
    anchor: A,
    items: Box<[I]>,
    end: PageEnd<C, D>,
    cut: Option<K>,
    folded_from: Option<K>,
    reached: Option<R>,
}

impl<A, I, C, D, K, R> QueryPage<A, I, C, D, K, R> {
    #[must_use]
    pub fn new(
        anchor: A,
        items: impl Into<Box<[I]>>,
        end: PageEnd<C, D>,
        cut: Option<K>,
        folded_from: Option<K>,
        reached: Option<R>,
    ) -> Self {
        Self {
            anchor,
            items: items.into(),
            end,
            cut,
            folded_from,
            reached,
        }
    }

    #[must_use]
    pub const fn anchor(&self) -> &A {
        &self.anchor
    }

    #[must_use]
    pub const fn items(&self) -> &[I] {
        &self.items
    }

    #[must_use]
    pub const fn end(&self) -> &PageEnd<C, D> {
        &self.end
    }

    #[must_use]
    pub const fn cut(&self) -> Option<&K> {
        self.cut.as_ref()
    }

    #[must_use]
    pub const fn folded_from(&self) -> Option<&K> {
        self.folded_from.as_ref()
    }

    #[must_use]
    pub const fn reached(&self) -> Option<&R> {
        self.reached.as_ref()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum QueryResult<P, R> {
    Accepted(P),
    Rejected(R),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Target<N, A> {
    name: N,
    arguments: A,
}

impl<N, A> Target<N, A> {
    #[must_use]
    pub const fn new(name: N, arguments: A) -> Self {
        Self { name, arguments }
    }

    #[must_use]
    pub const fn name(&self) -> &N {
        &self.name
    }

    #[must_use]
    pub const fn arguments(&self) -> &A {
        &self.arguments
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeliveryDiscipline {
    Lossless,
    Conflated,
    Credit,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Subscribe<T> {
    target: T,
}

impl<T> Subscribe<T> {
    #[must_use]
    pub const fn new(target: T) -> Self {
        Self { target }
    }

    #[must_use]
    pub const fn target(&self) -> &T {
        &self.target
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CreditError;

impl fmt::Display for CreditError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("credit must be a positive frame count")
    }
}

impl std::error::Error for CreditError {}

pub trait PositiveFrameCount {
    fn is_positive(&self) -> bool;
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct PositiveCredit<N>(N);

impl<N: PositiveFrameCount> PositiveCredit<N> {
    pub fn try_new(frames: N) -> Result<Self, CreditError> {
        if frames.is_positive() {
            Ok(Self(frames))
        } else {
            Err(CreditError)
        }
    }
}

impl<N> PositiveCredit<N> {
    #[must_use]
    pub const fn frames(&self) -> &N {
        &self.0
    }

    #[must_use]
    pub fn into_frames(self) -> N {
        self.0
    }
}

pub use crate::subscription_payload::FrameOrigin;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SubscriptionFrame<S, P> {
    /// Unrecorded signal fragment. Uses the existing origin/payload body.
    Signal { origin: FrameOrigin, payload: P },
    Lossless { origin: FrameOrigin, payload: P },
    Conflated {
        origin: FrameOrigin,
        slot: Option<S>,
        folded: u32,
        payload: P,
    },
    Credit {
        origin: FrameOrigin,
        payload: P,
        pending_after: u64,
    },
    RetentionComplete { anchor: P, delivered: u64 },
}

pub trait SubscriptionTerminationDomain {
    type ResetFloorOrCursor: Clone + fmt::Debug + Eq;
    type StructureCursor: Clone + fmt::Debug + Eq;
    type AuthoringEnvironment: Clone + fmt::Debug + Eq;
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct NoTerminationPayload;

impl SubscriptionTerminationDomain for NoTerminationPayload {
    type ResetFloorOrCursor = std::convert::Infallible;
    type StructureCursor = std::convert::Infallible;
    type AuthoringEnvironment = std::convert::Infallible;
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SubscriptionEndReason<T: SubscriptionTerminationDomain> {
    ByClient,
    ConsumerBehind,
    TargetGone,
    Withdrawn,
    SessionClosed,
    ResetRequired {
        floor_or_cursor: T::ResetFloorOrCursor,
    },
    ScopeGone {
        cursor: T::StructureCursor,
    },
    IncompatibleClient {
        required_environment: T::AuthoringEnvironment,
    },
    Complete,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SubscriptionEnded<T: SubscriptionTerminationDomain, A, D> {
    reason: SubscriptionEndReason<T>,
    diagnostic: D,
    anchor: A,
}

impl<T: SubscriptionTerminationDomain, A, D> SubscriptionEnded<T, A, D> {
    #[must_use]
    pub const fn new(reason: SubscriptionEndReason<T>, diagnostic: D, anchor: A) -> Self {
        Self {
            reason,
            diagnostic,
            anchor,
        }
    }

    #[must_use]
    pub const fn reason(&self) -> &SubscriptionEndReason<T> {
        &self.reason
    }

    #[must_use]
    pub const fn diagnostic(&self) -> &D {
        &self.diagnostic
    }

    #[must_use]
    pub const fn anchor(&self) -> &A {
        &self.anchor
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    struct TestFrameCount(u16);

    impl PositiveFrameCount for TestFrameCount {
        fn is_positive(&self) -> bool {
            self.0 > 0
        }
    }

    #[test]
    fn credit_rejects_zero() {
        assert_eq!(PositiveCredit::try_new(TestFrameCount(0)), Err(CreditError));
        assert_eq!(
            PositiveCredit::try_new(TestFrameCount(3)).map(PositiveCredit::into_frames),
            Ok(TestFrameCount(3))
        );
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    struct TestTermination;

    impl SubscriptionTerminationDomain for TestTermination {
        type ResetFloorOrCursor = &'static str;
        type StructureCursor = &'static str;
        type AuthoringEnvironment = &'static str;
    }

    #[test]
    fn subscription_termination_always_has_reason_diagnostic_and_anchor() {
        let ended = SubscriptionEnded::<TestTermination, _, _>::new(
            SubscriptionEndReason::TargetGone,
            "CIR-WIRE",
            7_u64,
        );
        assert_eq!(ended.reason(), &SubscriptionEndReason::TargetGone);
        assert_eq!(ended.diagnostic(), &"CIR-WIRE");
        assert_eq!(ended.anchor(), &7);
    }

    #[test]
    fn the_three_payload_carrying_reasons_hold_their_value() {
        let reset = SubscriptionEndReason::<TestTermination>::ResetRequired {
            floor_or_cursor: "floor-3",
        };
        let gone = SubscriptionEndReason::<TestTermination>::ScopeGone { cursor: "cursor-9" };
        let incompatible = SubscriptionEndReason::<TestTermination>::IncompatibleClient {
            required_environment: "env-2",
        };

        assert!(matches!(
            reset,
            SubscriptionEndReason::ResetRequired {
                floor_or_cursor: "floor-3"
            }
        ));
        assert!(matches!(
            gone,
            SubscriptionEndReason::ScopeGone { cursor: "cursor-9" }
        ));
        assert!(matches!(
            incompatible,
            SubscriptionEndReason::IncompatibleClient {
                required_environment: "env-2"
            }
        ));
    }
}
