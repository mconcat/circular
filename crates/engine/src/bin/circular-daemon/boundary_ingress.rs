
const NOT_IN_EXPORT_SECTION: &str = "not present in this plan's export section";

#[derive(Clone)]
pub(crate) struct ServerIngress {
    pub(crate) diagnostics: crate::diagnostics::Diagnostics,
    published: Arc<arc_swap::ArcSwap<crate::kernel::system::SystemPublication>>,
    journal: Option<engine::ProductDurableArrivalJournal>,
    limits: crate::daemon::runtime_arrival_retention::RuntimeArrivalLimits,
}
impl ServerRead {
    pub(crate) fn ingress(&self) -> Option<&ServerIngress> {
        self.input.as_ref()
    }
    pub(crate) fn approval_owner(&self) -> Option<RuntimeApprovalQueue> {
        self.approval_owner.clone()
    }
    pub(crate) fn advanced_input_prefix(&self) -> Option<Self> {
        let journal = self
            .input
            .as_ref()
            .and_then(|input| input.journal.as_ref())?;
        let published = journal.read_view();
        if published.same(&self.store) {
            return None;
        }
        let through = self.store.end().max(published.origin());
        let applied = match self.publication().applied {
            crate::kernel::system::Applied::At(revision) => revision.get(),
            crate::kernel::system::Applied::NotRestored => return None,
        };
        let compatible = published.end() >= through
            && (through..published.end()).all(|index| {
                let Ok(Some(revision)) = published.row_revision(index) else {
                    return false;
                };
                revision.get() <= applied
            });
        if !compatible {
            return None;
        }
        let mut read = self.clone();
        read.store = published;
        Some(read)
    }
}
pub(crate) enum IngressRefusal {
    UnknownMount(String),
    /// The source owner's closed door carries its reason.
    NotAccepting(crate::kernel::actor::Closure),
    Storage(String),
    IdentityConflict,
    OutOfDomain(String),
}

impl IngressRefusal {
    fn storage(reason: impl Into<String>) -> Self {
        Self::Storage(reason.into())
    }

    fn of_actor(refusal: crate::kernel::actor::Refusal) -> Self {
        use crate::kernel::actor::{InjectionFailure, Refusal};
        match refusal {
            Refusal::NotAccepting(reason) => Self::NotAccepting(reason),
            Refusal::BackedUp => Self::NotAccepting(crate::kernel::actor::Closure::Pause),
            Refusal::Rejected(InjectionFailure::Recording(
                crate::arrival_commit::ArrivalCommitError::IdentityCarriedDifferentFacts { .. },
            )) => Self::IdentityConflict,
            Refusal::Rejected(reason) => {
                Self::storage(format!("boundary injection was not committed: {reason}"))
            }
        }
    }
}

impl std::fmt::Display for IngressRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownMount(reason) | Self::Storage(reason) | Self::OutOfDomain(reason) => {
                formatter.write_str(reason)
            }
            Self::NotAccepting(reason) => formatter.write_str(reason.rejection().message()),
            Self::IdentityConflict => formatter.write_str(
                circular_protocol::rejection_code::RejectionReason::IdempotencyConflict.message(),
            ),
        }
    }
}

enum MountInput {
    Inject(ProductPayload, circular_runtime::ExternalOrigin),
    TypeKeys(Value, crate::harness_session::KeyReply),
}

impl ServerIngress {
    pub(crate) fn recorder_stop(&self) -> Option<engine::ArrivalRecorderStop> {
        self.journal
            .as_ref()
            .and_then(engine::ProductDurableArrivalJournal::recorder_stop)
    }

    fn out_of_domain(
        binding: &crate::kernel::system::MountBinding,
        payload: &Value,
    ) -> Option<IngressRefusal> {
        let declared = binding.declared.as_ref()?;
        if circular_actors::value_inhabits(payload, declared) {
            return None;
        }
        Some(IngressRefusal::OutOfDomain(format!(
            "the injected value is outside this mount's declared domain; {}",
            circular_core::spelling::allowed([circular_core::spelling::ShapeText(
                declared.as_shape()
            )
            .to_string()])
        )))
    }

    pub(crate) fn journal_measure(
        &self,
    ) -> Option<Result<crate::daemon::runtime_arrival_retention::JournalMeasure, String>> {
        self.journal.as_ref().map(|journal| {
            crate::daemon::runtime_arrival_retention::JournalMeasure::of(journal, self.limits)
        })
    }

    pub(crate) fn inject(
        &self,
        mount: &PlanExportKey,
        payload: ProductPayload,
        origin: circular_runtime::ExternalOrigin,
    ) -> Result<(), IngressRefusal> {
        self.deliver(mount, MountInput::Inject(payload, origin))
    }

    pub(crate) fn type_keys(
        &self,
        mount: &PlanExportKey,
        payload: Value,
        reply: crate::harness_session::KeyReply,
    ) -> Result<(), IngressRefusal> {
        self.deliver(mount, MountInput::TypeKeys(payload, reply))
    }

    fn deliver(&self, mount: &PlanExportKey, input: MountInput) -> Result<(), IngressRefusal> {
        let entrance = self
            .published
            .load()
            .mounts
            .get(mount)
            .cloned()
            .ok_or_else(|| IngressRefusal::UnknownMount(NOT_IN_EXPORT_SECTION.to_owned()))?;
        let binding = entrance
            .binding
            .as_ref()
            .map_err(|reason| IngressRefusal::UnknownMount(reason.clone()))?;
        let value = match &input {
            MountInput::Inject(payload, _) => payload.value(),
            MountInput::TypeKeys(value, _) => value,
        };
        let refusal = Self::out_of_domain(binding, value);
        let (payload, origin) = match input {
            MountInput::TypeKeys(payload, reply) => {
                if let Some(refusal) = refusal {
                    return Err(refusal);
                }
                match payload {
                    Value::Bytes(bytes) => binding.input.address().type_keys(bytes, reply),
                    _ => reply.answer(Err(
                        circular_protocol::rejection_code::RejectionReason::InputNotAccepted,
                    )),
                }
                return Ok(());
            }
            MountInput::Inject(payload, origin) => (payload, origin),
        };
        let custody = &entrance.custody;
        {
            let mut custody = custody
                .lock()
                .map_err(|_| IngressRefusal::storage("the injection custody lock is poisoned"))?;
            match custody.begin(mount.clone(), origin.clone()) {
                InjectionLookup::Started => {}
                InjectionLookup::Awaiting => {
                    return Err(IngressRefusal::storage(
                        "an injection with this key is still being processed",
                    ));
                }
            }
        }
        let answered = match refusal {
            Some(refusal) => Err(refusal),
            None => binding
                .input
                .inject(binding.port.clone(), payload, origin.clone())
                .map(|_| ())
                .map_err(IngressRefusal::of_actor),
        };
        custody
            .lock()
            .map_err(|_| IngressRefusal::storage("the injection custody lock is poisoned"))?
            .finish(mount, &origin);
        answered
    }
}
