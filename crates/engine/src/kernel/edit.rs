
use super::{Address, capability, record::Issuer, share, system};
use crate::arrival_commit::{ArrivalCommitError, ArrivalCommitReceipt};
use crate::authoring_assembly::{
    admission,
    fold::{PlacedDeclaration, placed_declarations},
    ledger::AuthoringState,
    projection::AuthoredProjection,
    tables::DeclaredTables,
};
use crate::execution_profile::AuthoringBindings;
use circular_actors::{Condition, ConfigPath, capability_config};
use circular_core::{
    ActorType, ArrivalIndex, Boundary, BuiltinObservationName, Ceilings, EncodedPayload,
    PayloadVersionTag, RecordedInstant, RevisionEpochId, Value,
};
use circular_plan::{ActorId, ScopeId, SystemActor};
use circular_protocol::declaration_payload::{
    self, ActorDeclaration, CommandResult, Edit, Rejected,
};
use circular_protocol::rejection_code::RejectionReason;
use circular_runtime::{Capability, CapabilityQuestion, CapabilityRight, CapabilitySender};
use circular_store::{
    BoundaryFact, ObservationBucket, ObservationFact, ObservationItemKey, ObservationRecord,
    OpaqueId, ProductStore, Record, RecordHeader, RecordOrigin,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};
use tokio::sync::{mpsc, oneshot};

pub(crate) enum EditMessage {
    Request(capability::Request),
    Answer(capability::AnswerArrival),
    Approval(Result<circular_runtime::EffectOutcome<circular_runtime::EffectId>, String>),
    Recall {
        question: Box<[u8]>,
        reply: Address,
    },
    Read {
        name: String,
        args: Value,
        scope: ScopeId,
        reply: oneshot::Sender<Result<Value, Rejected>>,
    },
    Drain,
}

#[derive(Clone)]
pub(super) struct RequestFacts {
    pub(super) body: Vec<u8>,
    pub(super) action: Action,
    pub(super) sender: CapabilitySender,
    pub(super) right: CapabilityRight,
}

#[derive(Clone)]
pub(crate) enum Action {
    Edit(Edit),
    Rename(Option<String>),
    Retire,
}
impl Action {
    pub(crate) fn rename(
        value: Value,
    ) -> Result<Option<String>, declaration_payload::PayloadRejection> {
        use declaration_payload::PayloadRejection as E;
        let Value::Object(object) = value else {
            return Err(E::NotAnObject);
        };
        let mut fields = object.into_map();
        let name = match fields.remove("name").ok_or(E::MissingKey("name"))? {
            Value::Null => None,
            Value::String(name) => Some(name),
            _ => return Err(E::WrongCarrier { key: "name" }),
        };
        if let Some(key) = fields.into_keys().next() {
            return Err(E::UnknownKey(key));
        }
        Ok(name)
    }
    fn transition(
        body: &[u8],
        ceilings: Ceilings,
    ) -> Result<Self, declaration_payload::PayloadRejection> {
        match circular_core::decode(body, ceilings)
            .map_err(declaration_payload::PayloadRejection::Codec)?
        {
            Value::Null => Ok(Self::Retire),
            value => Self::rename(value).map(Self::Rename),
        }
    }
    pub(crate) fn partition(&self) -> circular_protocol::Partition {
        match self {
            Self::Edit(_) => circular_protocol::Partition::Declaration,
            Self::Rename(_) | Self::Retire => circular_protocol::Partition::LedgerTransition,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Recorded {
    pub(crate) question: RevisionEpochId,
    pub(crate) correlation: ArrivalIndex,
    pub(crate) applied: Option<RevisionEpochId>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Drained {
    pub(crate) answered: RevisionEpochId,
    pub(crate) declared: RevisionEpochId,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum End {
    Drained,
    Retired,
    Unexpected,
    Recording(ArrivalCommitError),
}

pub(crate) struct EditEnd {
    outcome: OnceLock<End>,
    wake: crate::wake::Wake,
    publication_wake: Arc<dyn Fn() + Send + Sync>,
    #[cfg(test)]
    held_accepted: std::sync::Mutex<Option<std::sync::mpsc::Sender<capability::HeldAccepted>>>,
    #[cfg(test)]
    recording_failure: std::sync::Mutex<Option<(RecordPoint, ArrivalCommitError)>>,
}
impl EditEnd {
    pub(crate) fn new(publication_wake: Arc<dyn Fn() + Send + Sync>) -> std::io::Result<Arc<Self>> {
        Ok(Arc::new(Self {
            outcome: OnceLock::new(),
            wake: crate::wake::Wake::new()?,
            publication_wake,
            #[cfg(test)]
            held_accepted: Default::default(),
            #[cfg(test)]
            recording_failure: Default::default(),
        }))
    }
    #[cfg(test)]
    pub(crate) fn hold_accepted(&self) -> std::sync::mpsc::Receiver<capability::HeldAccepted> {
        let (send, receive) = std::sync::mpsc::channel();
        *self.held_accepted.lock().unwrap() = Some(send);
        receive
    }
    #[cfg(test)]
    pub(super) fn take_accepted_hold(
        &self,
    ) -> Option<std::sync::mpsc::Sender<capability::HeldAccepted>> {
        self.held_accepted.lock().unwrap().take()
    }
    #[cfg(test)]
    pub(crate) fn fail_recording(&self, point: RecordPoint, reason: ArrivalCommitError) {
        *self.recording_failure.lock().unwrap() = Some((point, reason));
    }
    #[cfg(test)]
    fn recording_failure(&self, point: RecordPoint) -> Option<ArrivalCommitError> {
        let mut failure = self.recording_failure.lock().unwrap();
        if failure.as_ref().is_some_and(|(at, _)| *at == point) {
            failure.take().map(|(_, reason)| reason)
        } else {
            None
        }
    }
    pub(crate) fn outcome(&self) -> Option<&End> {
        self.outcome.get()
    }
    pub(crate) fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        self.wake.as_fd()
    }
    fn set(&self, outcome: End) {
        let _ = self.outcome.set(outcome);
        self.wake.notify();
        (self.publication_wake)();
    }
}
#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecordPoint {
    Disposition,
    Answer,
}

struct EditLifetime {
    end: Arc<EditEnd>,
    outcome: End,
}
impl Drop for EditLifetime {
    fn drop(&mut self) {
        self.end.set(self.outcome.clone());
    }
}

#[derive(Clone)]
pub(crate) struct Publication(Arc<arc_swap::ArcSwapOption<AuthoringState>>);
pub(crate) struct Publisher {
    cell: Publication,
    wake: Arc<dyn Fn() + Send + Sync>,
}
impl Publication {
    pub(crate) fn load(&self) -> Option<Arc<AuthoringState>> {
        self.0.load_full()
    }
    pub(crate) fn channel(wake: Arc<dyn Fn() + Send + Sync>) -> (Self, Publisher) {
        let cell = Self(Arc::new(arc_swap::ArcSwapOption::empty()));
        (cell.clone(), Publisher { cell, wake })
    }
}
impl Publisher {
    fn publish(&self, state: Arc<AuthoringState>) {
        self.cell.0.store(Some(state));
        (self.wake)();
    }
}

pub(crate) struct Inbox {
    own: Address<EditMessage>,
    receive: mpsc::UnboundedReceiver<EditMessage>,
    drained: oneshot::Sender<Drained>,
    end: Arc<EditEnd>,
    door: Arc<super::actor::Door>,
}
pub(crate) struct Assembly {
    pub(crate) root: capability::Root<capability::Edit>,
    pub(crate) door: capability::EditDoor,
    pub(crate) publication: Publication,
    pub(crate) publisher: Publisher,
    pub(crate) end: Arc<EditEnd>,
    pub(crate) inbox: Inbox,
    pub(super) answer: capability::Capability<capability::Answer>,
}
pub(crate) struct Opened {
    pub(crate) root: capability::Root<capability::Edit>,
    pub(crate) door: capability::EditDoor,
    pub(crate) publication: Publication,
    pub(crate) end: Arc<EditEnd>,
}
impl Assembly {
    pub(crate) fn into_parts(self) -> (Opened, Publisher, Inbox) {
        let Self {
            root,
            door,
            publication,
            publisher,
            end,
            inbox,
            ..
        } = self;
        (
            Opened {
                root,
                door,
                publication,
                end,
            },
            publisher,
            inbox,
        )
    }
    pub(crate) fn new(scope: ScopeId, wake: Arc<dyn Fn() + Send + Sync>) -> std::io::Result<Self> {
        let end = EditEnd::new(wake.clone())?;
        let (address, receive) = Address::channel();
        let (drained, notice) = oneshot::channel();
        let (publication, publisher) = Publication::channel(wake);
        Ok(Self {
            root: capability::Root::new(address.clone(), scope),
            door: capability::EditDoor::new(address.clone(), notice),
            answer: capability::Capability::<capability::Answer>::new(address.clone()),
            inbox: Inbox {
                own: address.clone(),
                receive,
                drained,
                end: end.clone(),
                door: address.door().clone(),
            },
            end,
            publication,
            publisher,
        })
    }
    pub(super) fn accepted(
        &self,
        commands: mpsc::UnboundedSender<system::Command>,
    ) -> capability::Capability<capability::Accepted> {
        capability::Capability::<capability::Accepted>::new(
            commands,
            self.answer.clone(),
            #[cfg(test)]
            self.end.clone(),
        )
    }
}

pub(crate) struct Accepted {
    all: share::Shares,
    delta: Option<(RevisionEpochId, share::Shares)>,
    reads: system::ReadShare,
}
impl Accepted {
    pub(super) fn new(
        targets: Option<(RevisionEpochId, &share::TargetSet)>,
        reads: system::ReadShare,
        declarations: &crate::RevisionDeclarations,
        revision: RevisionEpochId,
    ) -> Self {
        let delta =
            targets.map(|(base, chosen)| (base, share::shapes_for(declarations, revision, chosen)));
        Self {
            all: share::shapes_for(declarations, revision, &share::all()),
            delta,
            reads,
        }
    }
    pub(super) fn choose(
        self,
        previous_answer: Option<RevisionEpochId>,
    ) -> system::QuestionMaterial {
        let targets = match self.delta {
            Some((base, shares)) if previous_answer == Some(base) => {
                system::Targets::Delta { base, shares }
            }
            _ => system::Targets::All(self.all),
        };
        system::QuestionMaterial {
            targets,
            reads: self.reads,
        }
    }
}

#[derive(Clone, Default)]
struct Authoring {
    authority: Option<Arc<AuthoringState>>,
}

impl Authoring {
    fn created(creation: &circular_store::ProductCreation) -> Self {
        Self {
            authority: Some(Arc::new(AuthoringState::created(creation))),
        }
    }

    fn declared(&self) -> RevisionEpochId {
        RevisionEpochId::new(self.authority.as_ref().map_or(0, |state| state.cursor()))
    }

    fn open(&mut self, record: &Record<ProductStore>) {
        if let Record::Structure(row) = record
            && let circular_store::StructureFact::RunManifest(manifest) = row.fact()
            && self.authority.is_none()
        {
            self.authority = Some(Arc::new(AuthoringState::created(
                manifest.groups().revision().creation(),
            )));
        }
    }

    fn dispose(
        &mut self,
        body: &Disposition,
        action: &Action,
    ) -> Result<Option<crate::authoring_assembly::tables::Delta>, String> {
        let Disposition::Accepted {
            revision,
            transitions,
            terminal,
            ..
        } = body
        else {
            return Ok(None);
        };
        let before = self.authority.take().ok_or("edit has no creation")?;
        let (after, edit) = match (action, revision) {
            (Action::Edit(edit), Some(revision)) => {
                let (after, delta) = AuthoringState::fold_edit(
                    Arc::unwrap_or_clone(before),
                    edit.clone(),
                    revision.get(),
                    transitions,
                    terminal.clone(),
                )?;
                (after, Some(delta))
            }
            (Action::Rename(name), None) if *transitions == Value::Null => {
                let mut after = Arc::unwrap_or_clone(before);
                after.rename(name.clone());
                (after, None)
            }
            (Action::Retire, None) if *transitions == Value::Null => {
                let mut after = Arc::unwrap_or_clone(before);
                after.retire();
                (after, None)
            }
            _ => return Err("edit disposition does not match its request".into()),
        };
        self.authority = Some(Arc::new(after));
        Ok(edit)
    }
}

enum Arrived {
    Request(ArrivalIndex, RequestFacts),
    Answer(RevisionEpochId),
    Approval(
        ArrivalIndex,
        circular_runtime::EffectOutcome<circular_runtime::EffectId>,
    ),
}

fn arrived(record: &Record<ProductStore>) -> Result<Option<Arrived>, String> {
    let Record::Boundary(row) = record else {
        return Ok(None);
    };
    let BoundaryFact::Arrival {
        origin,
        arrival_index,
        body,
        ..
    } = row.fact()
    else {
        return Ok(None);
    };
    let circular_store::ArrivalOrigin::Capability {
        sender,
        question,
        right,
        correlation,
        ..
    } = origin.as_ref()
    else {
        return Ok(None);
    };
    let payload = body.payload().ok_or("edit arrival has no body")?;
    match (sender, question, right, correlation) {
        (
            CapabilitySender::Session { .. } | CapabilitySender::Actor(_),
            CapabilityQuestion::Request(key),
            CapabilityRight::Edit { .. },
            None,
        ) => {
            let edit = declaration_payload::decode_edit(
                payload.body(),
                Ceilings::for_boundary(Boundary::Journal),
            )
            .map_err(|error| error.to_string())?;
            if edit.commit_id.as_slice() != key.as_ref() {
                return Err("edit request and arrival key disagree".into());
            }
            Ok(Some(Arrived::Request(
                *arrival_index,
                RequestFacts {
                    body: payload.body().to_vec(),
                    action: Action::Edit(edit),
                    sender: sender.clone(),
                    right: right.clone(),
                },
            )))
        }
        (
            CapabilitySender::Session { .. },
            CapabilityQuestion::Arrival(index),
            CapabilityRight::Edit { .. },
            None,
        ) => {
            if index != arrival_index {
                return Err("pipeline request and arrival index disagree".into());
            }
            let action =
                Action::transition(payload.body(), Ceilings::for_boundary(Boundary::Journal))
                    .map_err(|error| error.to_string())?;
            Ok(Some(Arrived::Request(
                *arrival_index,
                RequestFacts {
                    body: payload.body().to_vec(),
                    action,
                    sender: sender.clone(),
                    right: right.clone(),
                },
            )))
        }
        (
            CapabilitySender::System(SystemActor::Pipeline),
            CapabilityQuestion::Revision(question),
            CapabilityRight::Answer,
            Some(_),
        ) => {
            let (Value::UInt(_) | Value::Null) = value(payload)? else {
                return Err("System answer is not an applied revision or Null".into());
            };
            Ok(Some(Arrived::Answer(*question)))
        }
        (
            CapabilitySender::System(SystemActor::Pipeline),
            CapabilityQuestion::Request(key),
            CapabilityRight::Answer,
            Some(request),
        ) => {
            let item = circular_runtime::EffectId::decode(key)
                .map_err(|e| format!("approval item: {e:?}"))?;
            let (result, _) = circular_runtime::decode_outcome(payload.body())
                .map_err(|e| format!("approval decision: {e:?}"))?;
            if !matches!(result, Ok(circular_runtime::OutcomePayload::Approval(_))) {
                return Err("edit approval arrival is not a decision".into());
            }
            Ok(Some(Arrived::Approval(
                *request,
                circular_runtime::EffectOutcome::new(item, result),
            )))
        }
        _ => Err("edit column has an unknown capability arrival".into()),
    }
}

pub(crate) fn approval_decision(
    record: &Record<ProductStore>,
) -> Result<
    Option<(
        ArrivalIndex,
        circular_runtime::EffectOutcome<circular_runtime::EffectId>,
    )>,
    String,
> {
    if super::record::owner(record) != &ActorId::System(SystemActor::Edit) {
        return Ok(None);
    }
    Ok(match arrived(record)? {
        Some(Arrived::Approval(index, outcome)) => Some((index, outcome)),
        _ => None,
    })
}

pub(crate) fn disposition(record: &Record<ProductStore>) -> Result<Option<Disposition>, String> {
    if super::record::owner(record) != &ActorId::System(SystemActor::Edit) {
        return Ok(None);
    }
    let Record::Observation(row) = record else {
        return Ok(None);
    };
    let payload = match row.fact() {
        ObservationFact::Lifecycle(payload) | ObservationFact::Diagnostic(payload) => payload,
        _ => return Ok(None),
    };
    let body = Disposition::decode(&value(payload)?)?;
    let circular_store::ClassKey::Observation(circular_store::ObservationKey::StreamItem(
        _,
        _,
        item,
    )) = record.header().key()
    else {
        return Err("edit disposition has an invalid observation key".into());
    };
    if item.kind() != &body.name()
        || matches!(row.fact(), ObservationFact::Diagnostic(_))
            != matches!(body, Disposition::Rejected { .. })
    {
        return Err("edit disposition envelope and body disagree".into());
    }
    Ok(Some(body))
}

struct Planned {
    plan: AuthoredProjection,
    pending: Option<Material>,
}

struct Material {
    base: RevisionEpochId,
    delta: crate::authoring_assembly::tables::Delta,
}
impl Material {
    fn accept(
        self,
        before: &share::BaseInlets,
        plan: &AuthoredProjection,
        declarations: &crate::RevisionDeclarations,
        reads: system::ReadShare,
        revision: RevisionEpochId,
    ) -> Accepted {
        let targets = before.as_ref().ok().map(|before| {
            let reshaped = share::reshaped(before, declarations.parts().1.resolved_inlets());
            share::targets(&self.delta, &reshaped, plan, declarations)
        });
        Accepted::new(
            targets.as_ref().map(|chosen| (self.base, chosen)),
            reads,
            declarations,
            revision,
        )
    }
}

pub(crate) struct Revision {
    flat: Result<crate::declarations::FlatRevision, crate::declarations::DeclarationsError>,
    planned: Option<Planned>,
}

impl Revision {
    fn settled(&mut self) {
        self.planned = None;
    }

    fn answered(&mut self) {
        if let Some(planned) = &mut self.planned {
            planned.pending = None;
        }
    }

    fn split(
        &mut self,
        revision: RevisionEpochId,
        resolved: &mut share::BaseInlets,
    ) -> Option<Result<Accepted, String>> {
        let Planned { plan, pending } = self.planned.take()?;
        let ports = crate::declarations::resolve_ports(&plan, &self.flat);
        let before = std::mem::replace(
            resolved,
            ports
                .as_ref()
                .map(|ports| Arc::new(ports.inlets()))
                .map_err(Clone::clone),
        );
        pending.map(|material| {
            let ports = ports?;
            let declarations = crate::RevisionDeclarations::attach(
                self.flat.as_ref().map_err(ToString::to_string)?.clone(),
                &ports,
            );
            let reads = system::ReadShare::from_plan(&plan, &ports, &declarations);
            Ok(material.accept(&before, &plan, &declarations, reads, revision))
        })
    }
}

pub(crate) struct RevisionHistory {
    answered: RevisionEpochId,
    revisions: BTreeMap<RevisionEpochId, Result<crate::declarations::FlatRevision, String>>,
}

pub(crate) struct Through<T = crate::declarations::FlatRevision> {
    pub(crate) last: RevisionEpochId,
    pub(crate) revisions: BTreeMap<RevisionEpochId, Result<T, String>>,
}

impl RevisionHistory {
    pub(crate) fn through(mut self, last: RevisionEpochId) -> Result<Through, String> {
        if last < self.answered || !self.revisions.contains_key(&last) {
            return Err("the edit prefix does not hold System's last question".into());
        }
        self.revisions.retain(|at, _| *at <= last);
        Ok(Through {
            last,
            revisions: self.revisions,
        })
    }
}

pub(crate) struct Boot<T = Revision> {
    authoring: Authoring,
    resolved: share::BaseInlets,
    requests: BTreeMap<ArrivalIndex, RequestState>,
    answered: RevisionEpochId,
    revisions: BTreeMap<RevisionEpochId, T>,
    issuer: Issuer,
}

pub(crate) type Live = Boot<Result<Accepted, String>>;

impl Default for Boot {
    fn default() -> Self {
        Self {
            authoring: Authoring::default(),
            resolved: Ok(Arc::new(BTreeMap::new())),
            requests: BTreeMap::new(),
            answered: RevisionEpochId::EMPTY,
            revisions: BTreeMap::new(),
            issuer: Issuer::new(ActorId::System(SystemActor::Edit)),
        }
    }
}
impl<T> Boot<T> {
    /// Assembly hands edit only its own decoded approval opening.
    pub(crate) fn retain_approval(
        &mut self,
        index: ArrivalIndex,
        item: circular_runtime::EffectId,
    ) -> Result<(), String> {
        self.requests
            .get_mut(&index)
            .ok_or("approval opening has no edit request")?
            .await_approval(item)
    }
    pub(crate) fn declared(&self) -> RevisionEpochId {
        self.authoring.declared()
    }
    pub(crate) fn authority(&self) -> Option<&Arc<AuthoringState>> {
        self.authoring.authority.as_ref()
    }
}
impl Live {
    fn answer(&mut self, question: RevisionEpochId) {
        self.answered = self.answered.max(question);
        let answered = self.answered;
        self.revisions.retain(|revision, _| *revision > answered);
    }
}
impl Boot {
    /// Continue the declaration fold in the checkpoint writer. Only unresolved requests
    /// can produce another declaration. Return hands and activation material stay with edit.
    pub(crate) fn checkpoint_declarations(&self, oldest: RevisionEpochId) -> Self {
        Self {
            authoring: self.authoring.clone(),
            answered: self.answered,
            requests: self
                .requests
                .iter()
                .filter_map(|(&index, state)| {
                    Some((index, RequestState::new(state.facts()?.clone())))
                })
                .collect(),
            revisions: self
                .revisions
                .range(oldest..)
                .filter_map(|(&revision, entry)| {
                    Some((
                        revision,
                        Revision {
                            flat: Ok(entry.flat.as_ref().ok()?.clone()),
                            planned: None,
                        },
                    ))
                })
                .collect(),
            ..Self::default()
        }
    }

    pub(crate) fn flat_revision(
        &self,
        revision: RevisionEpochId,
    ) -> Option<&crate::declarations::FlatRevision> {
        self.revisions.get(&revision)?.flat.as_ref().ok()
    }

    pub(crate) fn discard_revisions_before(&mut self, revision: RevisionEpochId) {
        self.revisions.retain(|at, _| *at >= revision);
    }

    pub(crate) fn created(creation: &circular_store::ProductCreation) -> Self {
        Self {
            authoring: Authoring::created(creation),
            ..Self::default()
        }
    }
    pub(crate) fn split(mut self) -> (RevisionHistory, Live) {
        let accepted = self
            .revisions
            .iter_mut()
            .filter_map(|(&revision, entry)| {
                Some((revision, entry.split(revision, &mut self.resolved)?))
            })
            .collect();
        let history = self.take_history();
        (
            history,
            Live {
                authoring: self.authoring,
                resolved: self.resolved,
                requests: self.requests,
                answered: self.answered,
                revisions: accepted,
                issuer: self.issuer,
            },
        )
    }

    pub(crate) fn take_history(&mut self) -> RevisionHistory {
        RevisionHistory {
            answered: self.answered,
            revisions: std::mem::take(&mut self.revisions)
                .into_iter()
                .map(|(at, revision)| (at, revision.flat.map_err(|error| error.to_string())))
                .collect(),
        }
    }

    pub(crate) fn retain(
        &mut self,
        record: &Record<ProductStore>,
    ) -> Result<Option<crate::authoring_assembly::tables::Delta>, String> {
        self.fold(record, true, true)
    }

    /// A recorded prefix without custody operations needs only accepted declarations and history.
    pub(crate) fn retain_declarations(
        &mut self,
        record: &Record<ProductStore>,
    ) -> Result<Option<crate::authoring_assembly::tables::Delta>, String> {
        self.fold(record, false, true)
    }

    pub(crate) fn retain_authority(
        &mut self,
        record: &Record<ProductStore>,
    ) -> Result<Option<crate::authoring_assembly::tables::Delta>, String> {
        self.fold(record, false, false)
    }

    fn fold(
        &mut self,
        record: &Record<ProductStore>,
        custody: bool,
        declarations: bool,
    ) -> Result<Option<crate::authoring_assembly::tables::Delta>, String> {
        self.authoring.open(record);
        if super::record::owner(record) != &ActorId::System(SystemActor::Edit) {
            return Ok(None);
        }
        if custody {
            self.issuer.retain(record)?;
        }
        match record {
            Record::Boundary(_) => {
                match arrived(record)? {
                    None => {}
                    Some(Arrived::Request(index, facts)) => {
                        self.requests
                            .entry(index)
                            .or_insert_with(|| RequestState::new(facts));
                    }
                    Some(Arrived::Answer(question)) => self.answer(question),
                    Some(Arrived::Approval(index, outcome)) if custody => {
                        self.requests
                            .get_mut(&index)
                            .ok_or("approval has no edit request")?
                            .decided(outcome)?;
                    }
                    Some(Arrived::Approval(..)) => {}
                }
                Ok(None)
            }
            Record::Observation(_) => match disposition(record)? {
                None => Ok(None),
                Some(body) => self.disposed(&body, record.header(), custody, declarations),
            },
            _ => Ok(None),
        }
    }

    fn answer(&mut self, question: RevisionEpochId) {
        if question <= self.answered {
            return;
        }
        let from = std::mem::replace(&mut self.answered, question);
        let mut crossed = self.revisions.range_mut(from..=question).rev();
        if let Some((_, base)) = crossed.next() {
            base.answered();
        }
        for (_, entry) in crossed {
            entry.settled();
        }
    }

    fn disposed(
        &mut self,
        body: &Disposition,
        header: &RecordHeader<ProductStore>,
        custody: bool,
        declarations: bool,
    ) -> Result<Option<crate::authoring_assembly::tables::Delta>, String> {
        let state = self
            .requests
            .get_mut(&body.request())
            .ok_or("edit disposition has no request")?;
        let action = &state
            .facts()
            .ok_or("edit disposition repeats a disposed request")?
            .action;
        let base = self.authoring.declared();
        let edit = self.authoring.dispose(body, action)?;
        state.dispose(body.request(), body.result(header));
        let Some(delta) = edit else {
            return Ok(None);
        };
        if !declarations {
            return Ok(Some(delta));
        }
        let after = self
            .authoring
            .authority
            .as_ref()
            .ok_or("edit has no creation")?;
        let revision = RevisionEpochId::new(after.cursor());
        let plan = after.current_plan().map_err(|error| error.to_string())?;
        let flat = crate::RevisionDeclarations::flat(&plan, crate::run_graph::flatten(&plan));
        let planned = custody.then(|| {
            if revision <= self.answered
                && let Some(previous) = self.revisions.get_mut(&base)
            {
                previous.settled();
            }
            Planned {
                plan,
                pending: (revision > self.answered).then(|| Material {
                    base,
                    delta: delta.clone(),
                }),
            }
        });
        self.revisions.insert(revision, Revision { flat, planned });
        Ok(Some(delta))
    }
}

#[derive(Clone)]
pub(crate) struct Reading {
    fold: Authoring,
    next: usize,
}
impl Reading {
    fn open(view: &circular_store::JournalView) -> Result<Self, String> {
        let position = view
            .sealed_structure_positions()?
            .into_iter()
            .next()
            .ok_or("the edit prefix has no creation")?;
        let creation = read_row(view, position)?;
        let Record::Structure(row) = &*creation else {
            return Err("the creation position is not a structure record".into());
        };
        let circular_store::StructureFact::RunManifest(manifest) = row.fact();
        Ok(Self {
            next: view.start().map_err(String::from)?,
            ..Self::created(manifest.groups().revision().creation())
        })
    }

    pub(crate) fn created(creation: &circular_store::ProductCreation) -> Self {
        Self {
            fold: Authoring::created(creation),
            next: 0,
        }
    }

    pub(crate) fn state(&self) -> Result<&AuthoringState, String> {
        self.fold
            .authority
            .as_deref()
            .ok_or_else(|| "the edit prefix has no creation".into())
    }

    fn to_position(
        &mut self,
        view: &circular_store::JournalView,
        end: usize,
    ) -> Result<(), String> {
        let end = end.min(view.sealed_end());
        while let Some(position) = next_accepted(view, self.next)? {
            if position >= end {
                break;
            }
            self.fold_accepted(view, position)?;
            self.next = position + 1;
        }
        self.next = self.next.max(end);
        Ok(())
    }

    fn to_commit(&mut self, view: &circular_store::JournalView, commit: u64) -> Result<(), String> {
        while let Some(position) = next_accepted(view, self.next)? {
            if view.row_commit(position).map_err(String::from)? > commit {
                self.next = position;
                return Ok(());
            }
            self.fold_accepted(view, position)?;
            self.next = position + 1;
        }
        self.next = self.next.max(view.sealed_end());
        Ok(())
    }

    fn next_edit(
        &mut self,
        view: &circular_store::JournalView,
        through: u64,
    ) -> Result<Option<crate::authoring_assembly::tables::Delta>, String> {
        while let Some(position) = next_accepted(view, self.next)? {
            let revision = view
                .row_revision(position)?
                .ok_or("an accepted edit disposition has no revision")?;
            if revision.get() > through {
                self.next = position;
                return Ok(None);
            }
            let delta = self.fold_accepted(view, position)?;
            self.next = position + 1;
            if delta.is_some() {
                return Ok(delta);
            }
        }
        self.next = self.next.max(view.sealed_end());
        Ok(None)
    }

    fn fold_accepted(
        &mut self,
        view: &circular_store::JournalView,
        position: usize,
    ) -> Result<Option<crate::authoring_assembly::tables::Delta>, String> {
        let row = read_row(view, position)?;
        if super::record::owner(&row) != &ActorId::System(SystemActor::Edit) {
            return Ok(None);
        }
        let body = disposition(&row)?.ok_or("an accepted edit position is not a disposition")?;
        let edit = ActorId::System(SystemActor::Edit);
        let request = view
            .first_arrival_position(&edit, body.request().get())?
            .ok_or("edit disposition has no request")?;
        let action = match arrived(&*read_row(view, request)?)? {
            Some(Arrived::Request(index, request)) if index == body.request() => request.action,
            _ => return Err("edit disposition has no request".into()),
        };
        self.fold.dispose(&body, &action)
    }
}

fn next_accepted(view: &circular_store::JournalView, from: usize) -> Result<Option<usize>, String> {
    view.first_lifecycle_position(&BuiltinObservationName::EditAccepted, from)
}

fn read_row(
    view: &circular_store::JournalView,
    position: usize,
) -> Result<std::borrow::Cow<'_, Record<ProductStore>>, String> {
    #[cfg(test)]
    READ_ROWS.with(|count| count.set(count.get() + 1));
    view.row(position)
}

#[cfg(test)]
thread_local! {
    static READ_ROWS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn thread_read_rows() -> u64 {
    READ_ROWS.with(std::cell::Cell::get)
}

pub(crate) fn system_question(record: &Record<ProductStore>) -> Option<RevisionEpochId> {
    if super::record::owner(record) != &ActorId::System(SystemActor::Pipeline) {
        return None;
    }
    let Record::Boundary(row) = record else {
        return None;
    };
    let BoundaryFact::Arrival { origin, .. } = row.fact() else {
        return None;
    };
    match origin.as_ref() {
        circular_store::ArrivalOrigin::Capability {
            sender: CapabilitySender::System(SystemActor::Edit),
            question: CapabilityQuestion::Revision(revision),
            right: CapabilityRight::Accepted,
            correlation: None,
            ..
        } => Some(*revision),
        _ => None,
    }
}

#[derive(Clone)]
pub(crate) struct History {
    view: Result<Option<circular_store::JournalView>, String>,
}
impl History {
    pub(crate) fn new(view: Result<Option<circular_store::JournalView>, String>) -> Self {
        Self { view }
    }
    fn view(&self) -> Result<&circular_store::JournalView, String> {
        self.view
            .as_ref()
            .map_err(Clone::clone)?
            .as_ref()
            .ok_or_else(|| "the root has no readable edit prefix".into())
    }
    pub(crate) fn reading_through_commit(&self, commit: u64) -> Result<Reading, String> {
        let view = self.view()?;
        let mut reading = Reading::open(view)?;
        reading.to_commit(view, commit)?;
        Ok(reading)
    }
    pub(crate) fn through_commit(&self, commit: u64) -> Result<AuthoringState, String> {
        Ok(self.reading_through_commit(commit)?.state()?.clone())
    }
    pub(crate) fn reading_at(&self, cursor: u64) -> Result<Reading, String> {
        reading_at(self.view()?, RevisionEpochId::new(cursor))
    }
    pub(crate) fn at_cursor(&self, cursor: u64) -> Result<AuthoringState, String> {
        authoring_at(self.view()?, RevisionEpochId::new(cursor))
    }
    pub(crate) fn advance_to(&self, reading: &mut Reading, cursor: u64) -> Result<(), String> {
        let view = self.view()?;
        if reading.state()?.cursor() > cursor {
            *reading = reading_at(view, RevisionEpochId::new(cursor))?;
            return Ok(());
        }
        while reading.next_edit(view, cursor)?.is_some() {}
        if reading.state()?.cursor() != cursor {
            return Err(format!("the edit prefix has no accepted revision {cursor}"));
        }
        Ok(())
    }
    pub(crate) fn index_after(&self, after: u64) -> usize {
        usize::try_from(after).unwrap_or(usize::MAX)
    }
    pub(crate) fn continue_to(&self, reading: &mut Reading, end: usize) -> Result<(), String> {
        reading.to_position(self.view()?, end)
    }
    pub(crate) fn next_edit(
        &self,
        reading: &mut Reading,
        through: u64,
    ) -> Result<Option<crate::authoring_assembly::tables::Delta>, String> {
        reading.next_edit(self.view()?, through)
    }
}

fn reading_at(
    view: &circular_store::JournalView,
    revision: RevisionEpochId,
) -> Result<Reading, String> {
    let mut reading = Reading::open(view)?;
    while reading.next_edit(view, revision.get())?.is_some() {}
    if reading.state()?.cursor() != revision.get() {
        return Err(format!(
            "the edit prefix has no accepted revision {}",
            revision.get()
        ));
    }
    Ok(reading)
}

pub(crate) fn authoring_at(
    view: &circular_store::JournalView,
    revision: RevisionEpochId,
) -> Result<AuthoringState, String> {
    Ok(reading_at(view, revision)?.state()?.clone())
}

pub(crate) fn recorded_request(
    view: &circular_store::JournalView,
    index: ArrivalIndex,
) -> Result<(Edit, AuthoringState, CapabilitySender), String> {
    let position = view
        .first_arrival_position(&ActorId::System(SystemActor::Edit), index.get())?
        .ok_or("edit request is absent from journal")?;
    let row = read_row(view, position)?;
    let Some(Arrived::Request(
        found,
        RequestFacts {
            action: Action::Edit(edit),
            sender,
            ..
        },
    )) = arrived(&row)?
    else {
        return Err("approval target is not an edit request".into());
    };
    if found != index {
        return Err("edit request is absent from journal".into());
    }
    let before = authoring_at(view, row.header().at().revision())?;
    Ok((edit, before, sender))
}

pub(crate) fn question_positions(
    view: &circular_store::JournalView,
) -> Result<Vec<(RevisionEpochId, usize)>, String> {
    let actor = ActorId::System(SystemActor::Pipeline);
    let mut questions = Vec::new();
    for position in view.arrival_positions_since(&actor, 0)? {
        if let Some(revision) = system_question(&*view.row(position)?) {
            questions.push((revision, position));
        }
    }
    Ok(questions)
}

fn value(payload: &EncodedPayload) -> Result<Value, String> {
    if payload.version_tag() != PayloadVersionTag::FIRST {
        return Err("unknown edit body version".into());
    }
    circular_core::decode(payload.body(), Ceilings::for_boundary(Boundary::Journal))
        .map_err(|error| error.to_string())
}
fn encoded(value: &Value) -> Result<EncodedPayload, system::RecordError> {
    let bytes = circular_core::encode(value, Ceilings::for_boundary(Boundary::Journal))
        .map_err(|error| system::RecordError::Construction(error.to_string()))?;
    Ok(EncodedPayload::new(PayloadVersionTag::FIRST, &bytes))
}

pub(super) fn empty_question() -> Result<EncodedPayload, system::RecordError> {
    encoded(&Value::Null)
}

pub(crate) enum Disposition {
    Accepted {
        request: ArrivalIndex,
        revision: Option<RevisionEpochId>,
        transitions: Value,
        terminal: Value,
    },
    Rejected {
        request: ArrivalIndex,
        rejected: Rejected,
    },
}
impl Disposition {
    pub(crate) fn request(&self) -> ArrivalIndex {
        match self {
            Self::Accepted { request, .. } | Self::Rejected { request, .. } => *request,
        }
    }
    fn name(&self) -> BuiltinObservationName {
        match self {
            Self::Accepted { .. } => BuiltinObservationName::EditAccepted,
            Self::Rejected { .. } => BuiltinObservationName::EditRejected,
        }
    }
    fn result(&self, header: &RecordHeader<ProductStore>) -> capability::EditAnswer {
        match self {
            Self::Accepted {
                revision: Some(_),
                terminal,
                ..
            } => capability::EditAnswer::AcceptedEdit {
                metadata: terminal.clone(),
                header: Box::new(header.clone()),
            },
            Self::Accepted { terminal, .. } => {
                capability::EditAnswer::Command(CommandResult::Accepted(
                    declaration_payload::Accepted::Transition(terminal.clone()),
                ))
            }
            Self::Rejected { rejected, .. } => {
                capability::EditAnswer::Command(CommandResult::Rejected(rejected.clone()))
            }
        }
    }
    fn value(&self) -> Value {
        let tag = Value::UInt(u64::from(self.name().tag()));
        let request = Value::UInt(self.request().get());
        Value::Array(match self {
            Self::Accepted {
                revision,
                transitions,
                terminal,
                ..
            } => vec![
                tag,
                request,
                revision.map_or(Value::Null, |revision| Value::UInt(revision.get())),
                transitions.clone(),
                terminal.clone(),
            ],
            Self::Rejected { rejected, .. } => vec![tag, request, rejected.to_value()],
        })
    }
    pub(crate) fn decode(value: &Value) -> Result<Self, String> {
        const ACCEPTED: u64 = BuiltinObservationName::EditAccepted.tag() as u64;
        const REJECTED: u64 = BuiltinObservationName::EditRejected.tag() as u64;
        let Value::Array(fields) = value else {
            return Err("edit disposition is not an array".into());
        };
        match fields.as_slice() {
            [
                Value::UInt(ACCEPTED),
                Value::UInt(request),
                Value::UInt(revision),
                transitions,
                terminal,
            ] => Ok(Self::Accepted {
                request: ArrivalIndex::new(*request),
                revision: Some(RevisionEpochId::new(*revision)),
                transitions: transitions.clone(),
                terminal: terminal.clone(),
            }),
            [
                Value::UInt(ACCEPTED),
                Value::UInt(request),
                Value::Null,
                Value::Null,
                terminal,
            ] => Ok(Self::Accepted {
                request: ArrivalIndex::new(*request),
                revision: None,
                transitions: Value::Null,
                terminal: terminal.clone(),
            }),
            [Value::UInt(REJECTED), Value::UInt(request), rejected] => Ok(Self::Rejected {
                request: ArrivalIndex::new(*request),
                rejected: Rejected::from_value(rejected.clone())
                    .map_err(|error| error.to_string())?,
            }),
            _ => Err("unknown edit disposition".into()),
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn arrival(
    issuer: &mut Issuer,
    column: &crate::ColumnJournal,
    time: &crate::actor_time::TimeActor,
    revision: RevisionEpochId,
    sender: CapabilitySender,
    question: CapabilityQuestion,
    right: CapabilityRight,
    correlation: Option<ArrivalIndex>,
    body: EncodedPayload,
) -> Result<ArrivalCommitReceipt, system::RecordError> {
    let sample = time
        .query_tick()
        .await
        .ok_or_else(|| system::RecordError::Construction("time actor stopped".into()))?;
    let (index, at) = issuer
        .arrival(sample, [], revision)
        .map_err(|error| system::RecordError::Construction(error.to_string()))?;
    let observed = RecordedInstant::from_millis(sample_millis(time, sample));
    let receipt = column
        .submit_capability(
            at,
            index,
            sender,
            question,
            right,
            correlation,
            body,
            observed,
        )
        .await
        .map_err(|_| system::RecordError::Submission(ArrivalCommitError::CoordinatorGone))?
        .map_err(system::RecordError::Submission)?;
    if receipt.needs_mailbox() {
        issuer
            .recorded(receipt.index())
            .map_err(|error| system::RecordError::Construction(error.to_string()))?;
    }
    Ok(receipt)
}
fn sample_millis(time: &crate::actor_time::TimeActor, sample: circular_core::Tick) -> u64 {
    let millis = u128::from(sample.get()) * 1_000 / u128::from(time.ticks_per_second().max(1));
    u64::try_from(millis).unwrap_or(u64::MAX)
}

pub(crate) struct Spawn {
    pub(crate) column: crate::ColumnJournal,
    pub(crate) boot: Live,
    pub(crate) accepted: capability::Capability<capability::Accepted>,
    pub(crate) publisher: Publisher,
    pub(crate) time: Arc<crate::actor_time::TimeActor>,
    pub(crate) bindings: AuthoringBindings,
    pub(crate) preparation: system::Preparation,
    pub(crate) approvals: crate::runtime_approval::ApprovalReturns,
}

struct RequestState {
    question: Option<Box<[u8]>>,
    disposition: RequestDisposition,
}
enum RequestDisposition {
    Open {
        facts: RequestFacts,
        replies: ReplyHands,
        approval: Option<ApprovalPhase>,
    },
    Disposed(capability::EditAnswer),
}
enum ApprovalPhase {
    Waiting(circular_runtime::EffectId),
    Decided(circular_runtime::EffectOutcome<circular_runtime::EffectId>),
}
enum ReplyHands {
    Sessions(Vec<oneshot::Sender<capability::EditAnswer>>),
    Member(Option<Address>),
}
impl RequestState {
    fn new(facts: RequestFacts) -> Self {
        let member = matches!(facts.sender, CapabilitySender::Actor(_));
        let question = match &facts.action {
            Action::Edit(edit) if member => Some(edit.commit_id.clone().into_boxed_slice()),
            _ => None,
        };
        Self {
            question,
            disposition: RequestDisposition::Open {
                facts,
                replies: if member {
                    ReplyHands::Member(None)
                } else {
                    ReplyHands::Sessions(Vec::new())
                },
                approval: None,
            },
        }
    }
    fn facts(&self) -> Option<&RequestFacts> {
        match &self.disposition {
            RequestDisposition::Open { facts, .. } => Some(facts),
            RequestDisposition::Disposed(_) => None,
        }
    }
    fn reply(&mut self, index: ArrivalIndex, reply: capability::Reply) {
        match (&mut self.disposition, reply) {
            (RequestDisposition::Disposed(result), reply) => {
                Self::send(self.question.as_deref(), index, reply, result.clone());
            }
            (
                RequestDisposition::Open {
                    replies: ReplyHands::Sessions(replies),
                    approval: None,
                    ..
                },
                capability::Reply::Session(reply),
            ) => replies.push(reply),
            (
                RequestDisposition::Open {
                    replies: ReplyHands::Member(address),
                    ..
                },
                capability::Reply::Member(reply),
            ) => *address = Some(reply),
            _ => unreachable!("the recorded sender determines its return hand"),
        }
    }
    fn dispose(&mut self, index: ArrivalIndex, result: capability::EditAnswer) {
        let old = std::mem::replace(
            &mut self.disposition,
            RequestDisposition::Disposed(result.clone()),
        );
        match old {
            RequestDisposition::Open {
                replies: ReplyHands::Sessions(replies),
                approval: None,
                ..
            } => {
                for reply in replies {
                    Self::send(
                        None,
                        index,
                        capability::Reply::Session(reply),
                        result.clone(),
                    );
                }
            }
            RequestDisposition::Open {
                replies: ReplyHands::Member(Some(reply)),
                ..
            } => {
                Self::send(
                    self.question.as_deref(),
                    index,
                    capability::Reply::Member(reply),
                    result,
                );
            }
            RequestDisposition::Open {
                replies: ReplyHands::Member(None),
                ..
            }
            | RequestDisposition::Disposed(_) => {}
            RequestDisposition::Open {
                replies: ReplyHands::Sessions(_),
                approval: Some(_),
                ..
            } => unreachable!("only members ask for approval"),
        }
    }
    fn await_approval(&mut self, item: circular_runtime::EffectId) -> Result<(), String> {
        let RequestDisposition::Open {
            replies: ReplyHands::Member(_),
            approval: approval @ None,
            ..
        } = &mut self.disposition
        else {
            return Err("only a pending member request can be submitted for approval".into());
        };
        *approval = Some(ApprovalPhase::Waiting(item));
        Ok(())
    }
    fn decided(
        &mut self,
        outcome: circular_runtime::EffectOutcome<circular_runtime::EffectId>,
    ) -> Result<(), String> {
        let RequestDisposition::Open {
            approval: Some(phase),
            ..
        } = &mut self.disposition
        else {
            return Err("approval decision has no waiting edit request".into());
        };
        let ApprovalPhase::Waiting(item) = phase else {
            return Ok(());
        };
        if item != outcome.correlation() {
            return Err("approval decision differs from request".into());
        }
        *phase = ApprovalPhase::Decided(outcome);
        Ok(())
    }
    fn waiting_approval(&self) -> Option<&circular_runtime::EffectId> {
        match &self.disposition {
            RequestDisposition::Open {
                approval: Some(ApprovalPhase::Waiting(item)),
                ..
            } => Some(item),
            _ => None,
        }
    }
    fn send(
        question: Option<&[u8]>,
        index: ArrivalIndex,
        reply: capability::Reply,
        result: capability::EditAnswer,
    ) {
        match reply {
            capability::Reply::Session(reply) => {
                let _ = reply.send(result);
            }
            capability::Reply::Member(reply) => {
                let _ = reply.send(super::Message::MemberAnswer(capability::MemberAnswer {
                    question: question.expect("member request has its question").into(),
                    correlation: Some(index),
                    result: result.into_command(),
                }));
            }
        }
    }
}

struct Task {
    own: Address<EditMessage>,
    approvals: crate::runtime_approval::ApprovalReturns,
    column: crate::ColumnJournal,
    fold: Live,
    accepted: capability::Capability<capability::Accepted>,
    publisher: Publisher,
    time: Arc<crate::actor_time::TimeActor>,
    bindings: AuthoringBindings,
    preparation: system::Preparation,
    outstanding: Option<RevisionEpochId>,
    answer_life: Option<oneshot::Receiver<()>>,
    previous_answer: Option<RevisionEpochId>,
    sending: bool,
    end: Arc<EditEnd>,
    door: Arc<super::actor::Door>,
}

pub(crate) fn spawn(
    runtime: &tokio::runtime::Handle,
    spawn: Spawn,
    inbox: Inbox,
) -> (tokio::task::JoinHandle<()>, oneshot::Receiver<()>) {
    let (ready, first) = oneshot::channel();
    let lifetime = EditLifetime {
        end: inbox.end.clone(),
        outcome: End::Unexpected,
    };
    let task = runtime.spawn(async move {
        let mut lifetime = lifetime;
        let mut task = Task {
            own: inbox.own.clone(),
            approvals: spawn.approvals,
            column: spawn.column,
            fold: spawn.boot,
            accepted: spawn.accepted,
            publisher: spawn.publisher,
            time: spawn.time,
            bindings: spawn.bindings,
            preparation: spawn.preparation,
            outstanding: None,
            answer_life: None,
            previous_answer: None,
            sending: true,
            end: inbox.end.clone(),
            door: inbox.door.clone(),
        };
        if let Err(error) = task.live(inbox, ready).await {
            if let system::RecordError::Submission(reason) = error {
                lifetime.outcome = End::Recording(reason);
            }
        }
    });
    (task, first)
}

pub(crate) struct MemberRights {
    approval: bool,
    capabilities: BTreeSet<&'static str>,
    required: BTreeSet<Capability>,
}

#[cfg(test)]
impl MemberRights {
    pub(crate) fn empty_for_test() -> Self {
        Self {
            approval: true,
            capabilities: BTreeSet::new(),
            required: BTreeSet::new(),
        }
    }
}

/// Borrow the placement so the approval row can read the exact declaration at this command.
pub(crate) struct Widening<'a> {
    pub(crate) placed: &'a PlacedDeclaration,
    pub(crate) capability: &'a str,
    pub(crate) slot: ConfigPath,
}

struct Prepared {
    widens_rights: bool,
    authority: Arc<AuthoringState>,
    resolved: share::BaseInlets,
    disposition: Disposition,
    accepted: Option<Result<Accepted, String>>,
}
impl Task {
    fn read(
        &self,
        name: String,
        args: Value,
        scope: ScopeId,
        reply: oneshot::Sender<Result<Value, Rejected>>,
    ) {
        let Some(authority) = self.fold.authoring.authority.clone() else {
            let reason = RejectionReason::Unresolved;
            let _ = reply.send(Err(
                reason.reject(circular_protocol::Partition::Query, reason.message())
            ));
            return;
        };
        let bindings = self.bindings.clone();
        let view = self.column.read_view();
        let preparation = self.preparation.clone();
        tokio::spawn(async move {
            let result = preparation
                .ask(move || {
                    Ok(crate::authoring_read::read(
                        &name, args, &scope, &authority, &view, &bindings,
                    ))
                })
                .await
                .unwrap_or_else(|_| {
                    let reason = RejectionReason::Unresolved;
                    Err(reason.reject(circular_protocol::Partition::Query, reason.message()))
                });
            let _ = reply.send(result);
        });
    }
    async fn live(
        &mut self,
        mut inbox: Inbox,
        ready: oneshot::Sender<()>,
    ) -> Result<(), system::RecordError> {
        self.publish()?;
        let _ = ready.send(());
        self.sending = false;
        let open: Vec<_> = self
            .fold
            .requests
            .iter()
            .filter(|(_, state)| state.facts().is_some())
            .map(|(index, state)| (*index, state.waiting_approval().cloned()))
            .collect();
        for (index, waiting) in open {
            if let Some(item) = waiting {
                self.approvals
                    .register_edit(item, self.own.clone())
                    .map_err(system::RecordError::Construction)?;
                continue;
            }
            self.dispose(index).await?;
            if self.retired() {
                return Ok(());
            }
        }
        self.sending = true;
        self.send_next();
        loop {
            let message = tokio::select! {
                message = inbox.receive.recv() => match message { Some(message) => message, None => return Ok(()) },
                answer = async { self.answer_life.as_mut().expect("enabled reply hand").await }, if self.answer_life.is_some() => {
                    self.answer_life = None;
                    if answer.is_err() { self.sending = false; }
                    self.send_next();
                    continue;
                }
            };
            match message {
                EditMessage::Request(request) => {
                    self.request(request).await?;
                    if self.retired() {
                        return Ok(());
                    }
                }
                EditMessage::Answer(answer) => self.answer(answer).await?,
                EditMessage::Approval(outcome) => self.approval(outcome).await?,
                EditMessage::Recall { question, reply } => self.recall(question, reply),
                EditMessage::Read {
                    name,
                    args,
                    scope,
                    reply,
                } => self.read(name, args, scope, reply),
                EditMessage::Drain => {
                    inbox.receive.close();
                    while let Some(message) = inbox.receive.recv().await {
                        match message {
                            EditMessage::Request(request) => {
                                self.request(request).await?;
                                if self.retired() {
                                    return Ok(());
                                }
                            }
                            EditMessage::Answer(answer) => self.answer(answer).await?,
                            EditMessage::Approval(outcome) => self.approval(outcome).await?,
                            EditMessage::Recall { question, reply } => self.recall(question, reply),
                            EditMessage::Read {
                                name,
                                args,
                                scope,
                                reply,
                            } => self.read(name, args, scope, reply),
                            EditMessage::Drain => {}
                        }
                    }
                    inbox.end.set(End::Drained);
                    let _ = inbox.drained.send(Drained {
                        answered: self.fold.answered,
                        declared: self.fold.declared(),
                    });
                    return Ok(());
                }
            }
        }
    }

    async fn request(&mut self, request: capability::Request) -> Result<(), system::RecordError> {
        let (facts, reply) = request.into_parts();
        let revision = self.fold.declared();
        let question = match &facts.action {
            Action::Edit(edit) => {
                CapabilityQuestion::Request(edit.commit_id.clone().into_boxed_slice())
            }
            Action::Rename(_) | Action::Retire => {
                CapabilityQuestion::Arrival(self.fold.issuer.next_index())
            }
        };
        let receipt = arrival(
            &mut self.fold.issuer,
            &self.column,
            &self.time,
            revision,
            facts.sender.clone(),
            question,
            facts.right.clone(),
            None,
            EncodedPayload::new(PayloadVersionTag::FIRST, &facts.body),
        )
        .await;
        let receipt = match receipt {
            Ok(receipt) => receipt,
            Err(system::RecordError::Submission(
                ArrivalCommitError::IdentityCarriedDifferentFacts { .. },
            )) if matches!(&facts.action, Action::Edit(_)) => {
                match reply {
                    capability::Reply::Session(reply) => {
                        let reason = RejectionReason::IdempotencyConflict;
                        let rejected = reason
                            .reject(circular_protocol::Partition::Declaration, reason.message());
                        let _ = reply.send(capability::EditAnswer::Command(
                            CommandResult::Rejected(rejected),
                        ));
                    }
                    capability::Reply::Member(reply) => {
                        let Action::Edit(edit) = &facts.action else {
                            unreachable!()
                        };
                        self.recall(edit.commit_id.clone().into_boxed_slice(), reply);
                    }
                }
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        self.fold
            .requests
            .entry(receipt.index())
            .or_insert_with(|| RequestState::new(facts))
            .reply(receipt.index(), reply);
        if receipt.needs_mailbox() {
            self.dispose(receipt.index()).await?;
        }
        Ok(())
    }

    fn recall(&mut self, question: Box<[u8]>, reply: Address) {
        if let Some((index, state)) = self
            .fold
            .requests
            .iter_mut()
            .find(|(_, state)| state.question.as_deref() == Some(question.as_ref()))
        {
            state.reply(*index, capability::Reply::Member(reply));
        } else {
            let reason = RejectionReason::UnknownQuestion;
            let _ = reply.send(super::Message::MemberAnswer(capability::MemberAnswer {
                question,
                correlation: None,
                result: CommandResult::Rejected(
                    reason.reject(circular_protocol::Partition::Declaration, reason.message()),
                ),
            }));
        }
    }

    async fn approval(
        &mut self,
        outcome: Result<circular_runtime::EffectOutcome<circular_runtime::EffectId>, String>,
    ) -> Result<(), system::RecordError> {
        let outcome = outcome.map_err(system::RecordError::Construction)?;
        let Some((&index, _)) = self
            .fold
            .requests
            .iter()
            .find(|(_, state)| state.waiting_approval() == Some(outcome.correlation()))
        else {
            return Ok(());
        };
        let body = circular_runtime::encode_outcome(outcome.result(), &[])
            .map_err(|e| system::RecordError::Construction(format!("approval decision: {e:?}")))?;
        let question = outcome
            .correlation()
            .question()
            .map_err(|e| system::RecordError::Construction(format!("approval item: {e:?}")))?;
        let revision = self.fold.declared();
        arrival(
            &mut self.fold.issuer,
            &self.column,
            &self.time,
            revision,
            CapabilitySender::System(SystemActor::Pipeline),
            CapabilityQuestion::Request(question.into()),
            CapabilityRight::Answer,
            Some(index),
            EncodedPayload::new(PayloadVersionTag::FIRST, &body),
        )
        .await?;
        self.fold
            .requests
            .get_mut(&index)
            .expect("recorded request")
            .decided(outcome)
            .map_err(system::RecordError::Construction)?;
        self.dispose(index).await
    }

    async fn open_approval(
        &mut self,
        index: ArrivalIndex,
        request: &RequestFacts,
    ) -> Result<(), system::RecordError> {
        let Action::Edit(edit) = &request.action else {
            unreachable!("member edit")
        };
        let item = circular_runtime::EffectId::decode(&edit.commit_id).map_err(|e| {
            system::RecordError::Construction(format!("edit effect identity: {e:?}"))
        })?;
        let circular_runtime::EffectOccasion::Delivery(_, cause) = item.occasion() else {
            return Err(system::RecordError::Construction(
                "member edit has no causing arrival".into(),
            ));
        };
        let CapabilitySender::Actor(actor) = &request.sender else {
            unreachable!("member edit")
        };
        if item.actor() != actor || cause.producer() != actor {
            return Err(system::RecordError::Construction(
                "member edit cause is not its own arrival".into(),
            ));
        }
        let sample = self
            .time
            .query_tick()
            .await
            .ok_or_else(|| system::RecordError::Construction("time actor stopped".into()))?;
        let body = crate::restart_custody_codec::encode_approval_body(
            &crate::restart_custody_codec::ProductRestoreNestedCodec,
            &crate::restart_custody_codec::ApprovalRestoreBody {
                actor: actor.clone(),
                request_term: circular_runtime::EffectTerm::RequestApproval(
                    circular_runtime::ApprovalSpec::new(item.clone()),
                ),
                target: crate::restart_custody_codec::ApprovalTarget::Edit(index),
                cause: (ArrivalIndex::new(cause.sequence().get()), cause.clone()),
                submitted_at: RecordedInstant::from_millis(sample_millis(&self.time, sample)),
            },
        )
        .map_err(system::RecordError::Construction)?;
        self.column
            .submit_approval(crate::product_arrival_journal::ApprovalMutation::Open(
                item.clone(),
                body,
            ))
            .await
            .map_err(|_| system::RecordError::Submission(ArrivalCommitError::CoordinatorGone))?
            .map_err(system::RecordError::Submission)?;
        self.fold
            .requests
            .get_mut(&index)
            .expect("recorded request")
            .await_approval(item.clone())
            .map_err(system::RecordError::Construction)?;
        self.approvals
            .register_edit(item, self.own.clone())
            .map_err(system::RecordError::Construction)
    }

    async fn dispose(&mut self, index: ArrivalIndex) -> Result<(), system::RecordError> {
        let Some(RequestState {
            disposition:
                RequestDisposition::Open {
                    facts, approval, ..
                },
            ..
        }) = self.fold.requests.get(&index)
        else {
            return Err(system::RecordError::Construction(
                "edit can only resolve an open request".into(),
            ));
        };
        let request = facts.clone();
        let opened = approval.is_some();
        let denied = matches!(approval, Some(ApprovalPhase::Decided(outcome))
            if matches!(outcome.result(), Ok(circular_runtime::OutcomePayload::Approval(circular_runtime::ApprovalRequestOutcome::Denied))));
        let authority = self
            .fold
            .authoring
            .authority
            .as_ref()
            .ok_or_else(|| system::RecordError::Construction("edit has no creation".into()))?
            .clone();
        let requires_approval = !opened
            && member_requires_approval(
                member_rights(&request.sender, authority.current().tables()).as_ref(),
            );
        let prepared = if denied {
            let reason = RejectionReason::ApprovalDenied;
            Err(reason.reject(circular_protocol::Partition::Declaration, reason.message()))
        } else {
            let bindings = self.bindings.clone();
            let preparing = request.clone();
            let resolved = self.fold.resolved.clone();
            let view = opened.then(|| self.column.read_view());
            self.preparation
                .ask(move || {
                    let prepared = prepare(index, &preparing, &authority, resolved, &bindings);
                    if let Some(view) = view
                        && prepared.is_ok()
                    {
                        let (edit, before, _) = recorded_request(&view, index)?;
                        let contents =
                            crate::authoring_assembly::verb::edit_contents(&edit.commands);
                        if placed_declarations(&contents, before.current().tables())
                            != placed_declarations(&contents, authority.current().tables())
                        {
                            let reason = RejectionReason::RevisionConflict;
                            return Ok(Err(
                                reason.reject(preparing.action.partition(), reason.message())
                            ));
                        }
                    }
                    Ok(prepared)
                })
                .await
                .map_err(system::RecordError::Construction)?
        };
        let waiting = !opened
            && prepared
                .as_ref()
                .is_ok_and(|edit| requires_approval || edit.widens_rights);
        if waiting {
            return self.open_approval(index, &request).await;
        }
        let (disposition, accepted) = match prepared {
            Ok(prepared) => (
                prepared.disposition,
                Some((prepared.authority, prepared.resolved, prepared.accepted)),
            ),
            Err(rejected) => (
                Disposition::Rejected {
                    request: index,
                    rejected,
                },
                None,
            ),
        };
        #[cfg(test)]
        self.fail_recording(RecordPoint::Disposition)?;
        let result = self.record_disposition(&disposition).await?;
        if let Some((authority, resolved, accepted)) = accepted {
            let revision = RevisionEpochId::new(authority.cursor());
            self.fold.authoring.authority = Some(authority);
            self.fold.resolved = resolved;
            if let Some(accepted) = accepted {
                self.fold.revisions.insert(revision, accepted);
            }
        }
        if self.retired() {
            self.publish()?;
            self.end.set(End::Retired);
            self.door.close(super::actor::Closure::Stop);
        } else {
            self.send_next();
            self.publish()?;
        }
        self.fold
            .requests
            .get_mut(&index)
            .expect("recorded request")
            .dispose(index, result);
        Ok(())
    }

    async fn record_disposition(
        &mut self,
        disposition: &Disposition,
    ) -> Result<capability::EditAnswer, system::RecordError> {
        let sample = self
            .time
            .query_tick()
            .await
            .ok_or_else(|| system::RecordError::Construction("time actor stopped".into()))?;
        let revision = match disposition {
            Disposition::Accepted {
                revision: Some(revision),
                ..
            } => *revision,
            _ => self.fold.declared(),
        };
        let at = self
            .fold
            .issuer
            .observation(sample, revision)
            .map_err(|error| system::RecordError::Construction(error.to_string()))?;
        let bucket = ObservationBucket::from_millis(sample_millis(&self.time, sample));
        let item = ObservationItemKey::new(disposition.name(), OpaqueId::new(0));
        let payload = encoded(&disposition.value())?;
        let row = match disposition {
            Disposition::Accepted { .. } => {
                ObservationRecord::lifecycle(at, bucket, RecordOrigin::Stream, item, payload)
            }
            Disposition::Rejected { .. } => {
                ObservationRecord::diagnostic(at, bucket, RecordOrigin::Stream, item, payload)
            }
        };
        let result = disposition.result(row.header());
        self.column
            .submit_records(vec![Record::Observation(row)], Vec::new())
            .await
            .map_err(|_| system::RecordError::Submission(ArrivalCommitError::CoordinatorGone))?
            .map_err(system::RecordError::Submission)?;
        Ok(result)
    }

    async fn answer(
        &mut self,
        answer: capability::AnswerArrival,
    ) -> Result<(), system::RecordError> {
        #[cfg(test)]
        self.fail_recording(RecordPoint::Answer)?;
        let Recorded {
            question,
            correlation,
            applied,
        } = answer.recorded;
        arrival(
            &mut self.fold.issuer,
            &self.column,
            &self.time,
            question,
            answer.sender,
            CapabilityQuestion::Revision(question),
            CapabilityRight::Answer,
            Some(correlation),
            encoded(&applied.map_or(Value::Null, |applied| Value::UInt(applied.get())))?,
        )
        .await?;
        self.fold.answer(question);
        self.previous_answer = applied;
        if self.outstanding == Some(question) {
            self.outstanding = None;
            self.answer_life = None;
        }
        let _ = answer.reply.send(());
        self.send_next();
        Ok(())
    }

    fn send_next(&mut self) {
        if !self.sending || self.outstanding.is_some() {
            return;
        }
        let Some((revision, material)) = self.fold.revisions.pop_first() else {
            return;
        };
        let material = material.map(|accepted| accepted.choose(self.previous_answer));
        match self.accepted.send(revision, material) {
            Ok(answer) => {
                self.outstanding = Some(revision);
                self.answer_life = Some(answer);
            }
            Err(_) => self.sending = false,
        }
    }
    #[cfg(test)]
    fn fail_recording(&self, point: RecordPoint) -> Result<(), system::RecordError> {
        if let Some(reason) = self.end.recording_failure(point) {
            self.column.fail_recording(reason.clone());
            return Err(system::RecordError::Submission(reason));
        }
        Ok(())
    }
    fn retired(&self) -> bool {
        self.fold
            .authoring
            .authority
            .as_ref()
            .is_some_and(|state| state.retired())
    }
    fn publish(&self) -> Result<(), system::RecordError> {
        let authority = self
            .fold
            .authoring
            .authority
            .as_ref()
            .ok_or_else(|| system::RecordError::Construction("edit has no creation".into()))?;
        self.publisher.publish(authority.clone());
        Ok(())
    }
}

pub(crate) fn member_rights(
    sender: &CapabilitySender,
    tables: &DeclaredTables,
) -> Option<MemberRights> {
    let CapabilitySender::Actor(ActorId::Scoped {
        scope,
        local: circular_plan::LocalKey::Named(name),
    }) = sender
    else {
        return None;
    };
    let key = circular_runtime::product_identity::wire_named_actor(
        &circular_plan::NamedActorId::new(scope.clone(), name.clone()),
    );
    let declaration = tables.actors().get(&key)?;
    let actor_type = ActorType::from_str(&declaration.actor_type)?;
    let approval = capability_config::edit_grant((actor_type, &declaration.config))?;
    if *scope == ScopeId::root() {
        return Some(MemberRights {
            approval,
            capabilities: capability_config::NAMES
                .iter()
                .map(|(_, name, _)| *name)
                .collect(),
            required: Capability::ALL.into_iter().collect(),
        });
    }
    let policies = declaration
        .config
        .as_object()
        .and_then(|config| config.get(capability_config::FIELD))
        .and_then(Value::as_object);
    let capabilities = capability_config::NAMES
        .iter()
        .filter_map(|(_, name, _)| {
            policies
                .is_some_and(|policies| policies.contains_key(name))
                .then_some(*name)
        })
        .collect();
    Some(MemberRights {
        approval,
        capabilities,
        required: crate::actor_capability::required_rules(actor_type, &declaration.config)
            .map(|rule| rule.capability())
            .collect(),
    })
}

pub(crate) fn member_requires_approval(member: Option<&MemberRights>) -> bool {
    member.is_some_and(|member| member.approval)
}

pub(crate) fn widenings<'a>(
    declarations: &'a [PlacedDeclaration],
    member: &MemberRights,
) -> Vec<Widening<'a>> {
    let edit_none = |declaration: &ActorDeclaration| {
        ActorType::from_str(&declaration.actor_type)
            .and_then(|kind| capability_config::edit_grant((kind, &declaration.config)))
            == Some(false)
    };
    let mut rows = Vec::new();
    for placed in declarations {
        let mut slots = BTreeMap::new();
        let policy_slot = |name: &str| {
            ConfigPath::root()
                .join_key(capability_config::FIELD)
                .join_key(name)
        };
        let declaration = &placed.declaration;
        if let Some(actor_type) = ActorType::from_str(&declaration.actor_type) {
            for rule in crate::actor_capability::required_rules(actor_type, &declaration.config) {
                let capability = rule.capability();
                if let Some(name) = capability_config::name(capability) {
                    if !member.capabilities.contains(name) {
                        slots.insert(name, policy_slot(name));
                    }
                } else if !member.required.contains(&capability) {
                    let slot = match rule.condition() {
                        Condition::Always => ConfigPath::root(),
                        Condition::ConfigPresent(at)
                        | Condition::ConfigAbsent(at)
                        | Condition::ConfigEquals { at, .. } => at.clone(),
                    };
                    slots.entry(capability.as_str()).or_insert(slot);
                }
            }
        }
        if let Some(policies) = declaration
            .config
            .as_object()
            .and_then(|config| config.get(capability_config::FIELD))
            .and_then(Value::as_object)
        {
            for (name, _) in policies.iter() {
                if !member.capabilities.contains(name) {
                    slots.entry(name).or_insert_with(|| policy_slot(name));
                }
            }
        }
        let kept = match &placed.moved_from {
            Some(from) => placed.actor.scope.starts_with(&from.scope),
            None => placed.replaces.as_ref().is_some_and(|before| {
                before.actor_type == placed.declaration.actor_type && edit_none(before)
            }),
        };
        if member.approval && edit_none(&placed.declaration) && !kept {
            let edit = Capability::Edit;
            slots.insert(
                capability_config::name(edit).expect("registered Edit"),
                capability_config::approval_path(edit),
            );
        }
        rows.extend(slots.into_iter().map(|(capability, slot)| Widening {
            placed,
            capability,
            slot,
        }));
    }
    rows
}

fn prepare(
    index: ArrivalIndex,
    request: &RequestFacts,
    authority: &AuthoringState,
    before: share::BaseInlets,
    bindings: &AuthoringBindings,
) -> Result<Prepared, Rejected> {
    let partition = request.action.partition();
    let reject = |reason: RejectionReason| reason.reject(partition, reason.message());
    let tables = authority.current().tables();
    let member = match &request.sender {
        sender @ CapabilitySender::Actor(_) => Some(
            member_rights(sender, tables)
                .ok_or_else(|| reject(RejectionReason::RoleInsufficient))?,
        ),
        CapabilitySender::Session { .. } | CapabilitySender::System(_) => None,
    };
    let edit = match &request.action {
        Action::Edit(edit) => edit,
        Action::Rename(_) | Action::Retire => {
            let CapabilityRight::Edit { scope: granted } = &request.right else {
                return Err(reject(RejectionReason::RoleInsufficient));
            };
            if !granted.is_ancestor_of(&ScopeId::root()) {
                return Err(reject(RejectionReason::RoleInsufficient));
            }
            let mut after = authority.clone();
            match &request.action {
                Action::Rename(name) => after.rename(name.clone()),
                Action::Retire => after.retire(),
                Action::Edit(_) => unreachable!(),
            }
            return Ok(Prepared {
                widens_rights: false,
                authority: Arc::new(after),
                resolved: before,
                accepted: None,
                disposition: Disposition::Accepted {
                    request: index,
                    revision: None,
                    transitions: Value::Null,
                    terminal: Value::object([("at", Value::UInt(index.get()))]).expect("one field"),
                },
            });
        }
    };
    let scope = ScopeId::from_segments(
        edit.scope
            .iter()
            .map(circular_runtime::product_identity::scope_segment_from_wire)
            .collect::<Vec<_>>(),
    )
    .map_err(|_| reject(RejectionReason::MalformedPayload))?;
    let CapabilityRight::Edit { scope: granted } = &request.right else {
        return Err(reject(RejectionReason::RoleInsufficient));
    };
    let outside_scope = |writer: &str, asked: &ScopeId| {
        RejectionReason::RoleInsufficient.reject(
            partition,
            format!(
                "{writer} writes to {}, outside the access granted for {} and its descendants",
                asked.spelled(),
                granted.spelled()
            ),
        )
    };
    if !granted.is_ancestor_of(&scope) {
        return Err(outside_scope("the edit", &scope));
    }
    let contents = crate::authoring_assembly::verb::edit_contents(&edit.commands);
    for (command, content) in &contents {
        for scope in content.authoring_scopes() {
            let scope = ScopeId::from_segments(
                scope
                    .iter()
                    .map(circular_runtime::product_identity::scope_segment_from_wire)
                    .collect::<Vec<_>>(),
            )
            .map_err(|_| reject(RejectionReason::MalformedPayload))?;
            if !granted.is_ancestor_of(&scope) {
                let verb =
                    declaration_payload::decode_edit_command(edit.commands[*command].clone())
                        .ok()
                        .and_then(|decoded| {
                            crate::authoring_assembly::verb::ContentKind::of(decoded.verb)
                        })
                        .map_or("command", |kind| kind.as_str());
                return Err(admission::edit_rejection(
                    Some(*command),
                    outside_scope(&format!("its {verb}"), &scope),
                ));
            }
        }
    }
    let widens_rights = member.as_ref().is_some_and(|member| {
        !widenings(&placed_declarations(&contents, tables), member).is_empty()
    });
    let assembly_rejection =
        |error| admission::edit_rejection(None, admission::assembly_rejection(error, partition));
    authority
        .check_baseline(
            &edit.scope,
            edit.expected_revision.as_ref(),
            &edit.expected_environment,
        )
        .map_err(assembly_rejection)?;
    let (candidate, delta) = admission::edit_candidate(
        authority,
        edit.scope.clone(),
        edit.commands.clone(),
        partition,
    )?;
    let mut after = authority.clone();
    let promotion = after
        .promote_edit(
            authority,
            candidate,
            crate::authoring_assembly::ledger::EditBracket {
                commit_id: edit.commit_id.clone(),
                expected_revision: edit.expected_revision.clone(),
                expected_environment: edit.expected_environment.clone(),
            },
            &delta,
        )
        .map_err(assembly_rejection)?;
    let declarations =
        crate::RevisionDeclarations::admit(&promotion.plan, &promotion.ports, promotion.graph)
            .map_err(|error| error.to_string());
    let inlets = promotion.ports.inlets();
    let targets =
        before
            .as_ref()
            .ok()
            .zip(declarations.as_ref().ok())
            .map(|(before, declarations)| {
                let reshaped = share::reshaped(before, &inlets);
                let chosen = share::targets(&delta, &reshaped, &promotion.plan, declarations);
                let selected = crate::execution_profile::standing_targets(
                    &delta,
                    &chosen,
                    &reshaped,
                    declarations,
                );
                (chosen, selected, reshaped)
            });
    bindings
        .admit_standing_actors(
            &promotion.plan,
            &inlets,
            targets
                .as_ref()
                .map(|(_, selected, reshaped)| (selected, reshaped)),
            || authority.current_plan(),
        )
        .map_err(assembly_rejection)?;
    let terminal = promotion
        .terminal
        .expect("edit promotion supplies terminal metadata");
    let disposition = Disposition::Accepted {
        request: index,
        revision: Some(RevisionEpochId::new(promotion.cursor)),
        transitions: after.edit_transitions().map_err(assembly_rejection)?,
        terminal,
    };
    let resolved = Ok(Arc::new(inlets));
    let accepted = declarations.map(|declarations| {
        Accepted::new(
            targets
                .as_ref()
                .map(|(chosen, _, _)| (RevisionEpochId::new(authority.cursor()), chosen)),
            system::ReadShare::from_plan(&promotion.plan, &promotion.ports, &declarations),
            &declarations,
            RevisionEpochId::new(promotion.cursor),
        )
    });
    Ok(Prepared {
        widens_rights,
        authority: Arc::new(after),
        resolved,
        disposition,
        accepted: Some(accepted),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authoring_assembly::tables::{Actors, DeclaredActor};
    use circular_plan::{LocalKey, Name, NamedActorId, ScopeSeg};
    use circular_protocol::declaration_payload::{ActorFlags, PlanActorKey};
    use circular_protocol::scope_identity::ActorLocal;

    fn agent_decl(edit_approval: &str) -> DeclaredActor {
        DeclaredActor {
            actor_type: "agent".to_owned(),
            config: Value::object([
                ("harness", Value::string("pi")),
                ("transport", Value::string("pty")),
                (
                    "capabilities",
                    Value::object([(
                        "Edit",
                        Value::object([("approval", Value::string(edit_approval))])
                            .expect("Edit policy"),
                    )])
                    .expect("capabilities"),
                ),
            ])
            .expect("agent config"),
            config_refs: Vec::new(),
            flags: ActorFlags::default(),
        }
    }

    #[test]
    fn root_scope_agent_starts_with_full_capabilities_while_child_scope_stays_bounded() {
        let mut tables = DeclaredTables::default();
        let root_key = circular_runtime::product_identity::wire_named_actor(&NamedActorId::new(
            ScopeId::root(),
            Name::from_normalized("mind"),
        ));
        let child_scope = ScopeId::root()
            .append_segment(ScopeSeg::Child(Name::from_normalized("worker")))
            .unwrap();
        let child_key = circular_runtime::product_identity::wire_named_actor(&NamedActorId::new(
            child_scope.clone(),
            Name::from_normalized("sub"),
        ));
        tables.put::<Actors>(root_key, agent_decl("none"));
        tables.put::<Actors>(child_key, agent_decl("none"));

        let root_sender = CapabilitySender::Actor(ActorId::Scoped {
            scope: ScopeId::root(),
            local: LocalKey::Named(Name::from_normalized("mind")),
        });
        let child_sender = CapabilitySender::Actor(ActorId::Scoped {
            scope: child_scope,
            local: LocalKey::Named(Name::from_normalized("sub")),
        });

        let root_rights = member_rights(&root_sender, &tables).expect("root rights");
        let child_rights = member_rights(&child_sender, &tables).expect("child rights");
        assert!(!member_requires_approval(Some(&root_rights)));

        let placed = [
            PlacedDeclaration {
                command: 0,
                template: None,
                actor: PlanActorKey {
                    scope: Vec::new(),
                    local: ActorLocal::parse("feed"),
                },
                declaration: ActorDeclaration {
                    actor_type: "request".to_owned(),
                    config: Value::object([
                        ("method", Value::string("get")),
                        ("url", Value::string("http://127.0.0.1:26657/status")),
                        (
                            "capabilities",
                            Value::object([(
                                "HttpFetch",
                                Value::object([("approval", Value::string("none"))]).unwrap(),
                            )])
                            .unwrap(),
                        ),
                    ])
                    .unwrap(),
                    config_refs: Vec::new(),
                },
                replaces: None,
                moved_from: None,
            },
            PlacedDeclaration {
                command: 1,
                template: None,
                actor: PlanActorKey {
                    scope: Vec::new(),
                    local: ActorLocal::parse("hook"),
                },
                declaration: ActorDeclaration {
                    actor_type: "webhook".to_owned(),
                    config: Value::object([
                        ("listen", Value::string("127.0.0.1:32180")),
                        ("path", Value::string("/hook")),
                    ])
                    .unwrap(),
                    config_refs: Vec::new(),
                },
                replaces: None,
                moved_from: None,
            },
        ];

        assert!(widenings(&placed, &root_rights).is_empty());
        let child_widenings = widenings(&placed, &child_rights);
        assert_eq!(child_widenings.len(), 2);
        assert_eq!(child_widenings[0].capability, "HttpFetch");
        assert_eq!(child_widenings[1].capability, "NetworkListen");
    }
}
