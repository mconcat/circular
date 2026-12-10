
use crate::actor_registry::RegistryProfile;
use crate::authoring_assembly::projection::AuthoredProjection;
use crate::run_graph::{GraphError, RunGraph};
use crate::tap_pilot::{FlatDeclarations, StandingDeclarations};
use circular_core::StreamIdentity;
use circular_plan::{Generation, GenerationVector, Incarnation, NamedActorId};

#[derive(Debug)]
pub enum DeclarationsError {
    Graph(crate::run_graph::GraphError),
}

impl std::fmt::Display for DeclarationsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Graph(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for DeclarationsError {}

#[derive(Clone, Debug)]
pub(crate) struct FlatRevision {
    pub(crate) graph: RunGraph,
    pub(crate) declarations: FlatDeclarations,
}

#[derive(Clone, Debug)]
pub struct RevisionDeclarations {
    graph: crate::run_graph::RunGraph,
    standing: crate::tap_pilot::StandingDeclarations,
}

impl RevisionDeclarations {
    pub(crate) fn parts(
        &self,
    ) -> (
        &crate::run_graph::RunGraph,
        &crate::tap_pilot::StandingDeclarations,
        RegistryProfile,
    ) {
        (&self.graph, &self.standing, self.standing.registry())
    }

    pub fn admit(
        plan: &AuthoredProjection,
        ports: &crate::ResolvedRevisionPorts,
        graph: Result<crate::run_graph::RunGraph, crate::run_graph::GraphError>,
    ) -> Result<Self, DeclarationsError> {
        Ok(Self::attach(Self::flat(plan, graph)?, ports))
    }

    pub(crate) fn flat(
        plan: &AuthoredProjection,
        graph: Result<RunGraph, GraphError>,
    ) -> Result<FlatRevision, DeclarationsError> {
        Ok(FlatRevision {
            graph: graph.map_err(DeclarationsError::Graph)?,
            declarations: FlatDeclarations::from_plan(plan),
        })
    }

    pub(crate) fn attach(flat: FlatRevision, ports: &crate::ResolvedRevisionPorts) -> Self {
        Self {
            graph: flat.graph,
            standing: StandingDeclarations::from_flat(flat.declarations, ports),
        }
    }

    #[must_use]
    pub const fn graph(&self) -> &crate::run_graph::RunGraph {
        &self.graph
    }
}

pub(crate) fn resolve_ports(
    plan: &AuthoredProjection,
    flat: &Result<FlatRevision, DeclarationsError>,
) -> Result<crate::ResolvedRevisionPorts, String> {
    let graph = flat
        .as_ref()
        .map(|flat| &flat.graph)
        .map_err(|DeclarationsError::Graph(error)| error);
    crate::ResolvedRevisionPorts::resolve(plan, graph, RegistryProfile::Published)
        .map_err(|error| error.to_string())
}

pub(crate) fn fresh_incarnation<R: StreamIdentity>(
    run: R,
    actor: &NamedActorId,
    generation: u64,
) -> Incarnation<R> {
    let mut generations = vec![Generation::new(0); actor.scope().depth() + 1];
    if let Some(own) = generations.last_mut() {
        *own = Generation::new(generation);
    }
    Incarnation::new(
        run,
        actor.as_scoped().clone(),
        GenerationVector::for_actor(actor.as_scoped(), generations)
            .expect("one generation per ancestor and actor"),
    )
}
