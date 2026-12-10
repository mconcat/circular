
use super::turn::{Behavior, ProductTypes};
use crate::actor_registry::RegistryProfile;
use crate::tap_pilot::{ProductGrantCatalog, StandingDeclarations, TapPilotActivationProfile};
use circular_plan::{ActorDecl, NamedActorId};
use circular_store::StreamId;
use std::sync::Arc;

pub(crate) struct Assembly {
    stream: StreamId,
    registry: RegistryProfile,
    profile: TapPilotActivationProfile<ProductTypes>,
    standing: StandingDeclarations,
    execution: Option<Arc<crate::execution_profile::ProductExecutionProfile>>,
}

#[derive(Debug)]
pub(crate) struct Unassembled {
    pub(crate) actor: NamedActorId,
    pub(crate) reason: String,
    pub(crate) detail: Option<circular_actors::FailureDetail>,
}

impl Unassembled {
    pub(crate) fn refused(
        actor: &NamedActorId,
        step: &str,
        failure: &crate::activation_detail::RegistrationFailure,
    ) -> Self {
        Self {
            actor: actor.clone(),
            reason: format!("{step}: {failure}"),
            detail: Some(failure.detail()),
        }
    }
}

impl Assembly {
    pub(crate) fn new(
        stream: StreamId,
        registry: RegistryProfile,
        grants: ProductGrantCatalog,
        standing: StandingDeclarations,
    ) -> Self {
        Self {
            stream,
            registry,
            profile: TapPilotActivationProfile::on_with_grants(registry, grants),
            standing,
            execution: None,
        }
    }

    pub(crate) fn executing(
        mut self,
        execution: Arc<crate::execution_profile::ProductExecutionProfile>,
    ) -> Self {
        self.execution = Some(execution);
        self
    }

    pub(crate) fn boarded(&self, actor_type: circular_core::ActorType) -> bool {
        crate::tap_pilot::actor_factory::<ProductTypes>(self.registry, actor_type).is_some()
    }

    pub(crate) fn behavior(
        &mut self,
        actor: &NamedActorId,
        declaration: &ActorDecl,
    ) -> Result<Behavior, Unassembled> {
        self.behavior_with_values(actor, declaration, &std::collections::BTreeMap::new())
    }

    pub(crate) fn behavior_with_values(
        &mut self,
        actor: &NamedActorId,
        declaration: &ActorDecl,
        held: &std::collections::BTreeMap<circular_core::FieldPath, circular_core::Value>,
    ) -> Result<Behavior, Unassembled> {
        if let Some(failure) = self.standing.refused(actor) {
            return Err(Unassembled::refused(
                actor,
                "declaration admission",
                failure,
            ));
        }
        let waiting = declaration
            .config_refs()
            .iter()
            .any(|reference| !held.contains_key(&reference.slot));
        let empty = std::collections::BTreeMap::new();
        let folded = crate::activation_config::fold_config_with_values(
            *declaration.domain().actor_type(),
            declaration.domain().config(),
            if waiting { &empty } else { held },
        )
        .map_err(|error| error.to_string());
        if waiting {
            let approval = crate::actor_approval::ApprovalDemand::from_config(folded.as_ref());
            return Ok(Behavior {
                execution: self.execution.clone(),
                id: actor.as_actor_id(),
                actor_type: *declaration.domain().actor_type(),
                incarnation: crate::declarations::fresh_incarnation(self.stream, actor, 0),
                config: declaration.domain().config().clone(),
                folded: folded.ok(),
                grants: None,
                actor: None,
                effects: None,
                timers: super::effect::Timers::default(),
                approval,
                source: None,
            });
        }
        let folded = folded.map_err(|reason| Unassembled {
            actor: actor.clone(),
            reason,
            detail: None,
        })?;
        if !declaration.config_refs().is_empty() {
            let paths = circular_actors::config_reference_paths(declaration.config_refs());
            circular_actors::admit_referenced_values(&folded, &paths).map_err(|error| {
                let failure = crate::activation_detail::RegistrationFailure::new(
                    crate::activation_detail::activation::config_admission(
                        folded.actor_type(),
                        match &error {
                            circular_actors::RegisteredCreateAdmissionError::Config(error) => {
                                Some(error)
                            }
                            _ => None,
                        },
                    ),
                    error.to_string(),
                );
                Unassembled::refused(actor, "reference config", &failure)
            })?;
        }
        let effective = if held.is_empty() {
            declaration.clone()
        } else {
            declaration.clone().with_config(
                circular_plan::Config::from_wire_value(folded.value()).map_err(|error| {
                    Unassembled {
                        actor: actor.clone(),
                        reason: error.to_string(),
                        detail: None,
                    }
                })?,
            )
        };
        let declaration = &effective;
        if let Some(failure) = crate::execution_profile::refused_capability_config(actor, &folded) {
            return Err(Unassembled::refused(actor, "capability config", &failure));
        }
        let authority = if !held.is_empty()
            && let Some(execution) = &self.execution
        {
            let prototype = self.standing.prototype_of(actor);
            let grants = execution.capability_grants_for(std::iter::once((
                prototype.as_ref().unwrap_or(actor),
                declaration,
            )));
            TapPilotActivationProfile::on_with_grants(self.registry, grants).activate_declared(
                &self.standing,
                actor,
                declaration,
                &folded,
            )
        } else {
            self.profile
                .activate_declared(&self.standing, actor, declaration, &folded)
        }
        .map_err(|error| Unassembled {
            actor: actor.clone(),
            reason: format!("{error}"),
            detail: Some(error.detail()),
        })?;
        let (mut instance, grants) = authority.into_actor_with_grants();
        let source = super::source::Plan::of(
            &folded,
            &instance,
            grants.network_listen_grant(),
            self.execution.as_deref(),
        )
        .map_err(|failure| Unassembled::refused(actor, "source", &failure))?;
        let effects = match &self.execution {
            Some(execution) => {
                super::effect::EffectPort::of(&actor.as_actor_id(), execution, &folded)
                    .map_err(|failure| Unassembled::refused(actor, "effect executors", &failure))?
            }
            None => None,
        };
        if let circular_actors::ProductActor::Agent(agent) = &mut instance {
            let session_transport = match &self.execution {
                Some(_) => effects
                    .as_deref()
                    .and_then(super::effect::EffectPort::session_transport),
                None => match circular_actors::agent_actor::declared_harness(&folded) {
                    Some(h) => super::effect::judged_session_transport(
                        crate::harness_adapter::declaration(h.as_str()),
                        &folded,
                    )
                    .map_err(|failure| Unassembled::refused(actor, "effect executors", &failure))?,
                    None => None,
                },
            };
            if let Some(transport) = session_transport {
                agent.enable_session(transport);
            }
        }
        Ok(Behavior {
            execution: self.execution.clone(),
            id: actor.as_actor_id(),
            actor_type: *declaration.domain().actor_type(),
            incarnation: crate::declarations::fresh_incarnation(self.stream, actor, 0),
            config: declaration.domain().config().clone(),
            approval: crate::actor_approval::ApprovalDemand::from_config(Ok(&folded)),
            folded: Some(folded),
            grants: Some(grants),
            actor: Some(instance),
            effects,
            timers: super::effect::Timers::default(),
            source,
        })
    }
}
