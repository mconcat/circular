
use super::Address;
use crate::authoring_assembly::projection::AuthoredProjection;
use crate::authoring_assembly::tables::{Change, Delta};
use crate::declarations::RevisionDeclarations;
use crate::inlet_preprocess::CompiledPreprocess;
use crate::run_graph::{GraphError, RunGraph};
use crate::tap_pilot::{FlatDeclarations, ProductGrantCatalog, StandingDeclarations};
use circular_actors::ResolvedInletShapes;
use circular_core::{RevisionEpochId, Stamp};
use circular_plan::{
    ActorDecl, ActorId, ActorType, EdgeId, Endpoint, Name, NamedActorId, PortId, ScopeId, ScopeSeg,
    WirePolicy,
};
use circular_protocol::declaration_payload::{DeclaredDelay, PlanActorKey};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use tokio::sync::Semaphore;

#[derive(Clone, PartialEq)]
pub(crate) struct InletShape {
    pub(crate) port: PortId,
    pub(crate) program: CompiledPreprocess,
    pub(crate) delay: DeclaredDelay,
    pub(crate) policy: WirePolicy,
}

#[derive(Clone, PartialEq)]
pub(crate) struct OutletShape {
    pub(crate) edge: EdgeId,
    pub(crate) to: Endpoint,
    pub(crate) wire: InletShape,
}

#[derive(Clone)]
pub(crate) struct ShareShape<D> {
    /// On a bound share in transit, the Activate records of the channels it replaces.
    rebind_causes: Vec<Stamp<ActorId>>,
    pub(crate) facts: ShareFacts,
    pub(crate) prototype: Option<Arc<CellPrototype<D>>>,
    declarations: D,
}

#[derive(Clone)]
pub(crate) struct ShareFacts {
    pub(crate) revision: RevisionEpochId,
    pub(crate) declaration: ActorDecl,
    pub(crate) inlets: BTreeMap<EdgeId, InletShape>,
    pub(crate) outlets: BTreeMap<PortId, Vec<OutletShape>>,
    pub(crate) cell: bool,
    pub(crate) refused: bool,
}

impl<D> std::ops::Deref for ShareShape<D> {
    type Target = ShareFacts;

    fn deref(&self) -> &ShareFacts {
        &self.facts
    }
}

impl<D> std::ops::DerefMut for ShareShape<D> {
    fn deref_mut(&mut self) -> &mut ShareFacts {
        &mut self.facts
    }
}

pub(crate) type FlatShare = ShareShape<FlatDeclarations>;
pub(crate) type AssemblyShare = ShareShape<AssemblyInputs>;

#[derive(Clone, Eq, PartialEq)]
pub(crate) struct AssemblyInputs {
    standing: Arc<StandingDeclarations>,
    grants: ProductGrantCatalog,
}

impl AssemblyInputs {
    fn assembly(&self, stream: circular_store::StreamId) -> super::assemble::Assembly {
        super::assemble::Assembly::new(
            stream,
            self.standing.registry(),
            self.grants.clone(),
            (*self.standing).clone(),
        )
    }
}

impl AssemblyShare {
    pub(crate) fn take_rebind_causes(material: &mut Arc<Self>) -> Vec<Stamp<ActorId>> {
        if material.rebind_causes.is_empty() {
            return Vec::new();
        }
        std::mem::take(&mut Arc::make_mut(material).rebind_causes)
    }

    pub(crate) fn assembly(&self, stream: circular_store::StreamId) -> super::assemble::Assembly {
        self.declarations.assembly(stream)
    }
}

impl ShareFacts {
    pub(crate) fn is_entry(&self) -> bool {
        circular_actors::is_entry_actor(*self.declaration.domain().actor_type())
    }

    fn same_as(&self, other: &Self) -> bool {
        self.declaration == other.declaration
            && self.refused == other.refused
            && self.inlets == other.inlets
            && self.outlets == other.outlets
    }
}

impl<D: Clone + PartialEq> ShareShape<D> {
    pub(crate) fn same_attempt(&self, other: &AssemblyShare) -> bool
    where
        D: PartialEq<AssemblyInputs>,
    {
        self.same_as(other) && self.declarations == other.declarations
    }

    pub(crate) fn same_as<E>(&self, other: &ShareShape<E>) -> bool
    where
        D: PartialEq<E>,
    {
        self.facts.same_as(&other.facts)
            && match (&self.prototype, &other.prototype) {
                (Some(before), Some(after)) => {
                    before.graph.same_as(&after.graph) && before.declarations == after.declarations
                }
                (None, None) => true,
                _ => false,
            }
    }

    pub(crate) fn restamp(&mut self, revision: RevisionEpochId) {
        self.revision = revision;
        if let Some(prototype) = &mut self.prototype {
            Arc::make_mut(prototype).graph.revision = revision;
        }
    }

    pub(crate) fn sends_on(&self, edge: &EdgeId) -> bool {
        self.outlets
            .values()
            .flatten()
            .any(|outlet| &outlet.edge == edge)
    }

    pub(crate) fn drop_outlet(&mut self, edge: &EdgeId) {
        for outlets in self.outlets.values_mut() {
            outlets.retain(|outlet| &outlet.edge != edge);
        }
        self.outlets.retain(|_, outlets| !outlets.is_empty());
    }

    pub(crate) fn sends_outbound(&self, edge: &EdgeId) -> bool {
        self.prototype.as_ref().is_some_and(|prototype| {
            prototype
                .graph
                .wiring
                .outbound
                .iter()
                .any(|c| &c.edge == edge)
        })
    }

    pub(crate) fn drop_outbound(&mut self, edge: &EdgeId) {
        if let Some(prototype) = &mut self.prototype {
            let graph = &mut Arc::make_mut(prototype).graph;
            Arc::make_mut(&mut graph.wiring)
                .outbound
                .retain(|crossing| &crossing.edge != edge);
        }
    }
}

pub(crate) fn producer(edge: &EdgeId) -> Option<&NamedActorId> {
    match edge {
        EdgeId::Declared { from, .. } | EdgeId::ConfigReference { from, .. } => Some(from.actor()),
        EdgeId::Outcome { .. } => None,
    }
}

pub(crate) fn under<'a, V>(
    actors: &'a BTreeMap<NamedActorId, V>,
    scope: &'a ScopeId,
) -> impl Iterator<Item = (&'a NamedActorId, &'a V)> + 'a {
    actors
        .range(NamedActorId::new(scope.clone(), Name::from_normalized(""))..)
        .take_while(move |(actor, _)| actor.scope().segments().starts_with(scope.segments()))
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct TargetSet {
    pub(crate) actors: BTreeSet<NamedActorId>,
    pub(crate) swept: BTreeSet<ScopeId>,
}

pub(crate) type BaseInlets = Result<Arc<BTreeMap<NamedActorId, ResolvedInletShapes>>, String>;

pub(crate) fn all() -> TargetSet {
    TargetSet {
        actors: BTreeSet::new(),
        swept: BTreeSet::from([ScopeId::root()]),
    }
}

pub(crate) fn reshaped<'a>(
    before: &BTreeMap<NamedActorId, ResolvedInletShapes>,
    after: impl IntoIterator<Item = (&'a NamedActorId, &'a ResolvedInletShapes)>,
) -> BTreeSet<NamedActorId> {
    let mut previous = before.iter().peekable();
    let mut changed = BTreeSet::new();
    for (actor, shapes) in after.into_iter().filter(|(_, shapes)| !shapes.is_empty()) {
        while let Some((removed, _)) = previous.next_if(|(key, _)| *key < actor) {
            changed.insert(removed.clone());
        }
        if previous
            .next_if(|(key, _)| *key == actor)
            .map(|(_, shapes)| shapes)
            != Some(shapes)
        {
            changed.insert(actor.clone());
        }
    }
    changed.extend(previous.map(|(actor, _)| actor.clone()));
    changed
}

pub(crate) fn targets(
    delta: &Delta,
    reshaped: &BTreeSet<NamedActorId>,
    plan: &AuthoredProjection,
    declarations: &RevisionDeclarations,
) -> TargetSet {
    let (graph, standing, _) = declarations.parts();
    let mut chosen = Chooser {
        graph,
        set: TargetSet::default(),
    };
    if chosen.delta(delta, plan).is_none() {
        return all();
    }
    for actor in reshaped {
        if standing.contains(actor) {
            chosen.actor(actor);
        }
    }
    chosen.set
}

struct Chooser<'a> {
    graph: &'a crate::run_graph::RunGraph,
    set: TargetSet,
}

impl Chooser<'_> {
    fn delta(&mut self, delta: &Delta, plan: &AuthoredProjection) -> Option<()> {
        for (key, change) in delta.actors().rows() {
            let actor = named(key)?;
            self.actor(&actor);
            self.sweep_child(&actor);
            if let Change::Put(declared) = change {
                for reference in &declared.config_refs {
                    self.endpoint(&named(&reference.from.0)?, Side::Outlet);
                }
            }
        }
        for (key, _) in delta.edges().rows() {
            self.endpoint(&named(&key.from.0)?, Side::Outlet);
            self.endpoint(&named(&key.to.0)?, Side::Inlet);
        }
        let templates: BTreeSet<&Name> = delta
            .templates()
            .rows()
            .iter()
            .map(|(name, _)| name)
            .collect();
        if !templates.is_empty() {
            let mut containers = Vec::new();
            bound_containers(plan, &templates, &mut containers);
            for container in containers {
                self.actor(&container);
                self.sweep_child(&container);
            }
        }
        Some(())
    }

    fn actor(&mut self, actor: &NamedActorId) {
        let target = self
            .template_container(actor.scope())
            .unwrap_or_else(|| actor.clone());
        self.set.actors.insert(target);
    }

    fn endpoint(&mut self, actor: &NamedActorId, side: Side) {
        if self.template_container(actor.scope()).is_none()
            && !self.graph.actors().contains_key(actor)
            && let Some(child) = child_scope(actor)
            && self
                .graph
                .scopes()
                .role_at(&child)
                .is_some_and(|role| !role.is_template())
        {
            let boundary = match side {
                Side::Outlet => ActorType::Output,
                Side::Inlet => ActorType::Input,
            };
            let leaves: Vec<NamedActorId> = under(self.graph.actors(), &child)
                .take_while(|(leaf, _)| leaf.scope() == &child)
                .filter(|(_, declaration)| *declaration.domain().actor_type() == boundary)
                .map(|(leaf, _)| leaf.clone())
                .collect();
            self.set.actors.extend(leaves);
            return;
        }
        self.actor(actor);
    }

    fn sweep_child(&mut self, actor: &NamedActorId) {
        if let Some(child) = child_scope(actor) {
            self.set.swept.insert(child);
        }
    }

    fn template_container(&self, scope: &ScopeId) -> Option<NamedActorId> {
        let segments = scope.segments();
        (1..=segments.len()).find_map(|depth| {
            let prefix = ScopeId::from_segments(segments[..depth].to_vec()).ok()?;
            if !self.graph.scopes().role_at(&prefix)?.is_template() {
                return None;
            }
            let ScopeSeg::Child(name) = &segments[depth - 1] else {
                return None;
            };
            Some(NamedActorId::new(prefix.parent()?, name.clone()))
        })
    }
}

#[derive(Clone, Copy)]
enum Side {
    Inlet,
    Outlet,
}

fn named(key: &PlanActorKey) -> Option<NamedActorId> {
    circular_runtime::product_identity::named_actor_from_wire(key).ok()
}

fn child_scope(actor: &NamedActorId) -> Option<ScopeId> {
    actor
        .scope()
        .append_segment(ScopeSeg::Child(actor.name().clone()))
        .ok()
}

fn bound_containers(
    plan: &AuthoredProjection,
    templates: &BTreeSet<&Name>,
    containers: &mut Vec<NamedActorId>,
) {
    for (actor, declaration) in plan.graph.actors() {
        let bound = declaration
            .domain()
            .config()
            .to_wire_value()
            .ok()
            .and_then(|config| {
                crate::authoring_assembly::fold::bound_template(
                    *declaration.domain().actor_type(),
                    &config,
                )
            });
        if let Some(Ok(name)) = bound
            && templates.contains(&name)
        {
            containers.push(actor.clone());
        }
    }
    for child in plan.graph.scopes.values() {
        bound_containers(child, templates, containers);
    }
}

pub(crate) struct Shares<S = AssemblyShare> {
    pub(crate) shapes: BTreeMap<NamedActorId, Option<S>>,
    pub(crate) swept: Vec<ScopeId>,
}

impl<S> Shares<S> {
    pub(crate) fn standing(self) -> BTreeMap<NamedActorId, S> {
        self.shapes
            .into_iter()
            .filter_map(|(actor, shape)| Some((actor, shape?)))
            .collect()
    }
}

pub(crate) fn shapes_for(
    declarations: &RevisionDeclarations,
    revision: RevisionEpochId,
    targets: &TargetSet,
) -> Shares {
    let (graph, table, _) = declarations.parts();
    let shares = flat_shapes_for(graph, table, revision, targets);
    Shares {
        shapes: shares
            .shapes
            .into_iter()
            .map(|(actor, shape)| {
                let shape = shape.map(|shape| shape.attach(table, ProductGrantCatalog::new()));
                (actor, shape)
            })
            .collect(),
        swept: shares.swept,
    }
}

pub(crate) fn flat_shapes_for(
    graph: &RunGraph,
    table: &FlatDeclarations,
    revision: RevisionEpochId,
    targets: &TargetSet,
) -> Shares<FlatShare> {
    let mut shapes: BTreeMap<NamedActorId, Option<FlatShare>> = targets
        .actors
        .iter()
        .map(|actor| (actor.clone(), None))
        .collect();
    for scope in &targets.swept {
        shapes.extend(under(graph.actors(), scope).map(|(actor, _)| (actor.clone(), None)));
    }
    for (actor, shape) in &mut shapes {
        let Some(declaration) = graph.actors().get(actor) else {
            continue;
        };
        *shape = Some(FlatShare {
            rebind_causes: Vec::new(),
            facts: ShareFacts {
                revision,
                declaration: declaration.clone(),
                inlets: BTreeMap::new(),
                outlets: BTreeMap::new(),
                cell: false,
                refused: table.refused(actor).is_some(),
            },
            prototype: flat_cell_prototype(graph, table, revision, actor).map(Arc::new),
            declarations: table.for_actors(std::iter::once(actor)),
        });
    }
    for edge in graph.edges() {
        let (from, to) = (edge.from().actor(), edge.to().actor());
        let sends = matches!(shapes.get(from), Some(Some(_)));
        let receives = matches!(shapes.get(to), Some(Some(_)));
        if !sends && !receives {
            continue;
        }
        let attrs = edge.attrs();
        let wire = InletShape {
            port: edge.to().port().clone(),
            program: edge.preprocess().for_edge(edge.id()).then(edge.hop()),
            delay: attrs.delay,
            policy: attrs.policy,
        };
        if let Some(Some(from)) = shapes.get_mut(from) {
            from.outlets
                .entry(edge.from().port().clone())
                .or_default()
                .push(OutletShape {
                    edge: edge.id().clone(),
                    to: edge.to().clone(),
                    wire: wire.clone(),
                });
        }
        if let Some(Some(to)) = shapes.get_mut(to) {
            to.inlets.insert(edge.id().clone(), wire);
        }
    }
    for crossing in graph.outbound() {
        if let Some(Some(to)) = shapes.get_mut(crossing.outer.actor()) {
            to.inlets
                .insert(crossing.edge.clone(), outbound_wire(crossing));
        }
    }
    Shares {
        shapes,
        swept: targets.swept.iter().cloned().collect(),
    }
}

impl FlatShare {
    pub(crate) fn same_flat_declarations(&self, other: &Self) -> bool {
        self.declarations == other.declarations
    }

    pub(crate) fn attach(
        self,
        standing: &StandingDeclarations,
        grants: ProductGrantCatalog,
    ) -> AssemblyShare {
        AssemblyShare {
            rebind_causes: Vec::new(),
            facts: self.facts,
            prototype: self
                .prototype
                .map(|prototype| Arc::new(Arc::unwrap_or_clone(prototype).attach(standing))),
            declarations: AssemblyInputs {
                standing: Arc::new(standing.for_flat(self.declarations)),
                grants,
            },
        }
    }
}

#[derive(Clone)]
pub(crate) enum Material {
    Exact(Arc<AssemblyShare>),
    Inherited(Arc<ShareShape<InheritedInputs>>),
}

#[derive(Clone, PartialEq)]
pub(crate) struct InheritedInputs(AssemblyInputs);

impl PartialEq<AssemblyInputs> for InheritedInputs {
    fn eq(&self, other: &AssemblyInputs) -> bool {
        self.0 == *other
    }
}

impl std::ops::Deref for Material {
    type Target = ShareFacts;

    fn deref(&self) -> &ShareFacts {
        match self {
            Self::Exact(shape) => &shape.facts,
            Self::Inherited(shape) => &shape.facts,
        }
    }
}

impl Material {
    pub(crate) fn configured(&self) -> Option<&AssemblyShare> {
        match self {
            Self::Exact(shape) if !shape.declaration.config_refs().is_empty() => Some(shape),
            _ => None,
        }
    }

    pub(crate) fn same_attempt(&self, other: &AssemblyShare) -> bool {
        match self {
            Self::Exact(shape) => shape.same_attempt(other),
            Self::Inherited(shape) => shape.same_attempt(other),
        }
    }

    pub(crate) fn inherit(
        actor: &NamedActorId,
        flat: FlatShare,
        exact: &BTreeMap<RevisionEpochId, Arc<AssemblyShare>>,
        execution: &crate::execution_profile::ProductExecutionProfile,
    ) -> Self {
        let (_, source) = exact
            .range(..=flat.revision)
            .next_back()
            .or_else(|| exact.first_key_value())
            .expect("the actor has its latest share");
        let inputs = |grants| {
            InheritedInputs(AssemblyInputs {
                standing: source.declarations.standing.clone(),
                grants,
            })
        };
        let declarations = inputs(actor_grants(actor, &flat.declaration, execution));
        Self::Inherited(Arc::new(ShareShape {
            rebind_causes: Vec::new(),
            facts: flat.facts,
            declarations,
            prototype: flat.prototype.map(|prototype| {
                let graph = Arc::unwrap_or_clone(prototype).graph;
                let declarations = inputs(graph.grants(execution));
                Arc::new(CellPrototype {
                    graph,
                    declarations,
                })
            }),
        }))
    }
}

fn actor_grants(
    actor: &NamedActorId,
    declaration: &ActorDecl,
    execution: &crate::execution_profile::ProductExecutionProfile,
) -> ProductGrantCatalog {
    execution.capability_grants_for(std::iter::once((actor, declaration)))
}

pub(crate) fn grant(
    actor: &NamedActorId,
    shape: &mut AssemblyShare,
    execution: &crate::execution_profile::ProductExecutionProfile,
) {
    shape.declarations.grants = actor_grants(actor, &shape.declaration, execution);
    if let Some(prototype) = &mut shape.prototype {
        let prototype = Arc::make_mut(prototype);
        prototype.declarations.grants = prototype.graph.grants(execution);
    }
}

#[derive(Clone)]
pub(crate) struct PrototypeGraph {
    pub(crate) revision: RevisionEpochId,
    pub(crate) authored_generation: u64,
    pub(crate) key_at: Option<circular_actors::PayloadPath>,
    wiring: Arc<PrototypeWiring>,
}

#[derive(Clone, PartialEq)]
struct PrototypeWiring {
    template: crate::run_graph::TemplateScope,
    admitted: circular_plan::AdmittedTemplate,
    inbound: Vec<crate::run_graph::KeyedCrossing>,
    outbound: Vec<crate::run_graph::BoundaryCrossing>,
}

impl PrototypeGraph {
    fn grants(
        &self,
        execution: &crate::execution_profile::ProductExecutionProfile,
    ) -> ProductGrantCatalog {
        execution.capability_grants_for(self.wiring.template.actors.iter())
    }

    fn inbound_crossings(
        &self,
    ) -> impl Iterator<Item = (EdgeId, &crate::run_graph::KeyedCrossing)> {
        self.wiring.inbound.iter().map(|crossing| {
            (
                crate::run_graph::container_inlet_edge(crossing, &self.wiring.template.container),
                crossing,
            )
        })
    }

    pub(crate) fn forward_edges(&self) -> BTreeMap<EdgeId, Vec<EdgeId>> {
        let mut edges = BTreeMap::<_, Vec<_>>::new();
        for (outer, crossing) in self.inbound_crossings() {
            edges.entry(outer).or_default().push(crossing.edge.clone());
        }
        edges
    }

    pub(crate) fn has_entry(&self) -> bool {
        self.wiring
            .template
            .actors
            .values()
            .any(|decl| circular_actors::is_entry_actor(*decl.domain().actor_type()))
    }

    pub(crate) fn keeps_cells_of(&self, earlier: &Self) -> bool {
        self.revision >= earlier.revision
            && self.authored_generation == earlier.authored_generation
            && self.key_at == earlier.key_at
    }

    fn same_as(&self, other: &Self) -> bool {
        self.authored_generation == other.authored_generation
            && self.key_at == other.key_at
            && self.wiring == other.wiring
    }
}

#[derive(Clone)]
pub(crate) struct CellPrototype<D = AssemblyInputs> {
    pub(crate) graph: PrototypeGraph,
    declarations: D,
}

impl CellPrototype<FlatDeclarations> {
    pub(crate) fn same_flat_material(&self, other: &Self) -> bool {
        self.graph.same_as(&other.graph) && self.declarations == other.declarations
    }

    pub(crate) fn attach(self, standing: &StandingDeclarations) -> CellPrototype {
        CellPrototype {
            graph: self.graph,
            declarations: AssemblyInputs {
                standing: Arc::new(standing.for_flat(self.declarations)),
                grants: ProductGrantCatalog::new(),
            },
        }
    }
}

impl CellPrototype {
    pub(crate) fn assembly(&self, stream: circular_store::StreamId) -> super::assemble::Assembly {
        self.declarations.assembly(stream)
    }

    pub(crate) fn standing(&self) -> &StandingDeclarations {
        &self.declarations.standing
    }

    pub(crate) fn same_material(&self, other: &Self) -> bool {
        self.graph.same_as(&other.graph) && self.declarations == other.declarations
    }
}

pub(crate) fn prototype_parts<'a>(
    graph: &'a RunGraph,
    container: &NamedActorId,
) -> Option<(
    &'a crate::run_graph::TemplateScope,
    &'a circular_plan::AdmittedTemplate,
)> {
    Some((
        graph.template(container)?,
        graph.admitted_template(container)?,
    ))
}

pub(crate) fn flat_cell_prototype(
    graph: &RunGraph,
    table: &FlatDeclarations,
    revision: RevisionEpochId,
    container: &NamedActorId,
) -> Option<CellPrototype<FlatDeclarations>> {
    let (template, admitted) = prototype_parts(graph, container)?;
    let container_decl = graph.actors().get(container)?;
    let declarations = table.for_actors(template.actors.keys());
    Some(CellPrototype {
        graph: PrototypeGraph {
            revision,
            authored_generation: container_decl.authored_generation(),
            key_at: crate::instance_journal::replicator_key_at(container_decl)
                .ok()
                .flatten(),
            wiring: Arc::new(PrototypeWiring {
                admitted: admitted.clone(),
                inbound: graph.keyed_into(container).cloned().collect(),
                outbound: graph
                    .outbound()
                    .iter()
                    .filter(|crossing| &crossing.container == container)
                    .cloned()
                    .collect(),
                template: template.clone(),
            }),
        },
        declarations,
    })
}

fn outbound_wire(crossing: &crate::run_graph::BoundaryCrossing) -> InletShape {
    InletShape {
        port: crossing.outer.port().clone(),
        program: crossing
            .preprocess
            .for_edge(&crossing.edge)
            .then(&crossing.hop),
        delay: crossing.attrs.delay,
        policy: crossing.attrs.policy,
    }
}

pub(crate) struct CellShapes<S = AssemblyShare> {
    pub(crate) actors: BTreeMap<NamedActorId, S>,
    pub(crate) forwards: BTreeMap<EdgeId, Vec<OutletShape>>,
}

pub(crate) fn cell_shapes(
    prototype: &CellPrototype,
    key: &circular_runtime::InstanceKey,
) -> Result<CellShapes, crate::run_graph::GraphError> {
    let inputs = &prototype.declarations;
    let cell = flat_cell_shapes(&prototype.graph, &inputs.standing, key)?;
    let actors = cell
        .actors
        .into_iter()
        .map(|(actor, shape)| {
            let declared = inputs.standing.prototype_of(&actor);
            let grants = inputs
                .grants
                .for_actors(std::iter::once(declared.as_ref().unwrap_or(&actor)));
            (actor, shape.attach(&inputs.standing, grants))
        })
        .collect();
    Ok(CellShapes {
        actors,
        forwards: cell.forwards,
    })
}

fn flat_cell_shapes(
    prototype: &PrototypeGraph,
    table: &FlatDeclarations,
    key: &circular_runtime::InstanceKey,
) -> Result<CellShapes<FlatShare>, GraphError> {
    let revision = prototype.revision;
    let cell =
        crate::run_graph::derive_cell(&prototype.wiring.template, &prototype.wiring.admitted, key)?;
    let mut actors: BTreeMap<NamedActorId, FlatShare> = cell
        .actors
        .iter()
        .filter(|(_, declaration)| !declaration.domain().actor_type().is_container())
        .map(|(actor, declaration)| {
            (
                actor.clone(),
                FlatShare {
                    rebind_causes: Vec::new(),
                    facts: ShareFacts {
                        revision,
                        declaration: declaration.clone(),
                        inlets: BTreeMap::new(),
                        outlets: BTreeMap::new(),
                        cell: true,
                        refused: table.refused(actor).is_some(),
                    },
                    prototype: None,
                    declarations: table.for_actors(std::iter::once(
                        table.prototype_of(actor).as_ref().unwrap_or(actor),
                    )),
                },
            )
        })
        .collect();
    for edge in &cell.edges {
        let attrs = edge.attrs();
        let wire = InletShape {
            port: edge.to().port().clone(),
            program: edge.preprocess().for_edge(edge.id()).then(edge.hop()),
            delay: attrs.delay,
            policy: attrs.policy,
        };
        if let Some(from) = actors.get_mut(edge.from().actor()) {
            from.outlets
                .entry(edge.from().port().clone())
                .or_default()
                .push(OutletShape {
                    edge: edge.id().clone(),
                    to: edge.to().clone(),
                    wire: wire.clone(),
                });
        }
        if let Some(to) = actors.get_mut(edge.to().actor()) {
            to.inlets.insert(edge.id().clone(), wire);
        }
    }
    let mut forwards: BTreeMap<EdgeId, Vec<OutletShape>> = BTreeMap::new();
    for (outer, crossing) in prototype.inbound_crossings() {
        let receiver = crate::run_graph::keyed_target(&crossing.inlet, key);
        let wire = InletShape {
            port: receiver.port().clone(),
            program: crossing
                .preprocess
                .for_edge(&crossing.edge)
                .then(&crossing.hop),
            delay: crossing.attrs.delay,
            policy: crossing.attrs.policy,
        };
        if let Some(to) = actors.get_mut(receiver.actor()) {
            to.inlets.insert(crossing.edge.clone(), wire.clone());
        }
        forwards.entry(outer).or_default().push(OutletShape {
            edge: crossing.edge.clone(),
            to: receiver,
            wire,
        });
    }
    for crossing in &prototype.wiring.outbound {
        let source =
            crate::run_graph::cell_endpoint(&prototype.wiring.admitted, &crossing.inner, key)?;
        if let Some(from) = actors.get_mut(source.actor()) {
            from.outlets
                .entry(source.port().clone())
                .or_default()
                .push(OutletShape {
                    edge: crossing.edge.clone(),
                    to: crossing.outer.clone(),
                    wire: outbound_wire(crossing),
                });
        }
    }
    Ok(CellShapes { actors, forwards })
}

pub(crate) type Credit = Arc<Semaphore>;

#[derive(Clone)]
pub(crate) struct InletWire {
    pub(crate) shape: InletShape,
    pub(crate) accepts_result: bool,
}

impl InletWire {
    pub(crate) fn bind(shape: InletShape, declaration: &ActorDecl) -> Self {
        fn rule_accepts_result(
            rule: &circular_actors::PortRule,
            port: &circular_actors::PortId,
        ) -> bool {
            rule.fixed()
                .inlets()
                .iter()
                .find(|inlet| inlet.id() == port)
                .is_some_and(circular_actors::InletSpec::accepts_result)
                || rule
                    .branches()
                    .iter()
                    .any(|branch| rule_accepts_result(branch.rule(), port))
        }
        let accepts_result = rule_accepts_result(
            circular_actors::get(*declaration.domain().actor_type()).ports(),
            &shape.port,
        );
        Self {
            shape,
            accepts_result,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct OutWire {
    pub(crate) edge: EdgeId,
    pub(crate) to: Endpoint,
    pub(crate) address: Address,
    pub(crate) credit: Option<Credit>,
}

impl PartialEq for OutWire {
    fn eq(&self, other: &Self) -> bool {
        self.edge == other.edge
            && self.to == other.to
            && self.address.same_channel(&other.address)
            && match (&self.credit, &other.credit) {
                (Some(left), Some(right)) => Arc::ptr_eq(left, right),
                (None, None) => true,
                _ => false,
            }
    }
}

type ForwardWires = BTreeMap<RevisionEpochId, BTreeMap<EdgeId, Vec<OutWire>>>;

/// Only wire changes need a revision entry. Older events use their preceding entry.
pub(crate) fn install_forward_wires(history: &mut ForwardWires, wires: ForwardWires) {
    for (revision, edges) in wires {
        if history
            .range(..revision)
            .next_back()
            .is_some_and(|(_, old)| old == &edges)
        {
            history.remove(&revision);
        } else {
            history.insert(revision, edges);
        }
    }
}

#[derive(Clone)]
pub(crate) struct Share {
    /// The member's own assembly material, carried back by its end notice.
    pub(crate) material: Arc<AssemblyShare>,
    pub(crate) revision: RevisionEpochId,
    pub(crate) declaration: ActorDecl,
    pub(crate) inlets: BTreeMap<EdgeId, InletWire>,
    pub(crate) outlets: BTreeMap<PortId, Vec<OutWire>>,
    pub(crate) prototype: Option<Arc<CellPrototype>>,
    pub(crate) cell: bool,
}

impl Share {
    pub(crate) fn set_rebind_causes(&mut self, causes: Vec<Stamp<ActorId>>) {
        if !causes.is_empty() {
            Arc::make_mut(&mut self.material).rebind_causes = causes;
        }
    }

    pub(crate) fn take_rebind_causes(&mut self) -> Vec<Stamp<ActorId>> {
        AssemblyShare::take_rebind_causes(&mut self.material)
    }
}

pub(crate) fn holds_back(policy: &WirePolicy) -> bool {
    !matches!(policy.delivery, circular_plan::Delivery::BestEffort { .. })
}
