use crate::query_positions::QueryPositions;
use crate::record::{
    BoundaryKey, Class, ClassKey, ObservationKey, Record, StoreSchema, StructureKey,
};
use circular_core::PortId;
use std::borrow::Cow;
use std::collections::HashMap;

/// The actor-wide range and the named port ranges share one publication boundary.
#[derive(Clone, Debug, Default)]
struct BoundaryColumn<T> {
    all: T,
    ports: HashMap<PortId, T>,
    diverged: bool,
}

type Coordinates = Vec<(u64, usize)>;

impl BoundaryColumn<Coordinates> {
    fn push(&mut self, port: Option<&PortId>, coordinate: (u64, usize)) {
        self.all.push(coordinate);
        match port {
            Some(port) => self.ports.entry(port.clone()).or_default().push(coordinate),
            None => self.diverged = true,
        }
    }
}

fn append_columns<K: Eq + std::hash::Hash>(
    index: &mut HashMap<K, BoundaryColumn<QueryPositions>>,
    batches: HashMap<K, BoundaryColumn<Coordinates>>,
) {
    for (key, batch) in batches {
        let column = index.entry(key).or_default();
        let single_batch_port = (!batch.diverged && batch.ports.len() == 1)
            .then(|| batch.ports.keys().next().cloned())
            .flatten();
        let shares_single_port = !column.diverged
            && match &single_batch_port {
                Some(port) => {
                    (column.ports.is_empty() && column.all.first().is_none())
                        || (column.ports.len() == 1 && column.ports.contains_key(port))
                }
                None => batch.all.is_empty(),
            };
        column.all.append(batch.all);
        if shares_single_port {
            if let Some(port) = single_batch_port {
                column.ports.insert(port, column.all.clone());
            }
        } else {
            column.diverged = true;
            append_sealed_batches(&mut column.ports, batch.ports);
        }
    }
}

pub(crate) enum BoundaryCoordinate<'a, S: StoreSchema> {
    Arrival(&'a S::ActorId, Option<&'a PortId>, u64),
    Emission(&'a S::Producer, &'a PortId, u64),
}

impl<S: StoreSchema> crate::BoundaryRecord<S> {
    pub(crate) fn coordinate(&self) -> Option<BoundaryCoordinate<'_, S>> {
        match (self.header().key(), self.fact()) {
            (
                ClassKey::Boundary(BoundaryKey::Arrival { actor, .. }),
                crate::BoundaryFact::Arrival {
                    inlet,
                    arrival_index,
                    ..
                },
            ) => Some(BoundaryCoordinate::Arrival(
                actor,
                inlet.as_ref(),
                arrival_index.get(),
            )),
            (
                ClassKey::Boundary(BoundaryKey::EmissionBody { producer, .. }),
                crate::BoundaryFact::EmissionBody { port, cause, .. },
            ) => Some(BoundaryCoordinate::Emission(producer, port, cause.get())),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct SurfaceIndex<S: StoreSchema> {
    manifest: bool,
    structure_positions: Vec<usize>,
    arrival_positions: HashMap<S::ActorId, BoundaryColumn<QueryPositions>>,
    emission_positions: HashMap<S::Producer, BoundaryColumn<QueryPositions>>,
    display_positions: HashMap<(S::Producer, S::DisplayKey), QueryPositions>,
    lifecycle_positions: HashMap<S::ObservationKindKey, QueryPositions>,
}

impl<S: StoreSchema> Default for SurfaceIndex<S> {
    fn default() -> Self {
        Self {
            manifest: false,
            structure_positions: Vec::new(),
            arrival_positions: HashMap::new(),
            emission_positions: HashMap::new(),
            display_positions: HashMap::new(),
            lifecycle_positions: HashMap::new(),
        }
    }
}

fn append_sealed_batches<K: Eq + std::hash::Hash>(
    index: &mut HashMap<K, QueryPositions>,
    batches: HashMap<K, Vec<(u64, usize)>>,
) {
    for (key, batch) in batches {
        index.entry(key).or_default().append(batch);
    }
}

impl<S: StoreSchema> SurfaceIndex<S> {
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn observe_appended(&mut self, index: usize, record: &Record<S>) {
        if let ClassKey::Structure(StructureKey::Manifest) = record.header().key() {
            self.manifest = true;
        }
        if record.header().class() == Class::Structure {
            self.structure_positions.push(index);
        }
    }

    pub(crate) fn observe_sealed<'r>(
        &mut self,
        rows: impl IntoIterator<Item = (usize, Cow<'r, Record<S>>)>,
    ) where
        S: 'r,
    {
        let mut arrivals = HashMap::<_, BoundaryColumn<Coordinates>>::new();
        let mut emissions = HashMap::<_, BoundaryColumn<Coordinates>>::new();
        let mut lifecycles = HashMap::<_, Vec<(u64, usize)>>::new();
        let mut displays = HashMap::<_, Vec<(u64, usize)>>::new();
        for (position, record) in rows {
            match &*record {
                Record::Boundary(row) => match row.coordinate() {
                    Some(BoundaryCoordinate::Arrival(actor, port, ordinal)) => arrivals
                        .entry(actor.clone())
                        .or_default()
                        .push(port, (ordinal, position)),
                    Some(BoundaryCoordinate::Emission(producer, port, cause)) => emissions
                        .entry(producer.clone())
                        .or_default()
                        .push(Some(port), (cause, position)),
                    None => {}
                },
                Record::Observation(row)
                    if matches!(
                        row.fact(),
                        crate::ObservationFact::Lifecycle(_) | crate::ObservationFact::Restart(_)
                    ) =>
                {
                    if let ClassKey::Observation(ObservationKey::StreamItem(_, _, item)) =
                        row.header().key()
                    {
                        lifecycles
                            .entry(item.kind().clone())
                            .or_default()
                            .push((position as u64, position));
                    }
                }
                Record::Display(row) => {
                    let ClassKey::Display { key, .. } = row.header().key() else {
                        unreachable!("display key")
                    };
                    displays
                        .entry((row.header().at().producer().clone(), key.clone()))
                        .or_default()
                        .push((row.header().at().sequence().get(), position));
                }
                _ => {}
            }
        }
        append_columns(&mut self.arrival_positions, arrivals);
        append_columns(&mut self.emission_positions, emissions);
        append_sealed_batches(&mut self.lifecycle_positions, lifecycles);
        append_sealed_batches(&mut self.display_positions, displays);
    }

    pub(crate) fn note_manifest(&mut self) {
        self.manifest = true;
    }

    pub(crate) fn has_manifest(&self) -> bool {
        self.manifest
    }

    pub(crate) fn structure_count_before(&self, end: usize) -> usize {
        self.structure_positions.partition_point(|at| *at < end)
    }

    pub(crate) fn structure_positions_before(
        &self,
        end: usize,
    ) -> impl Iterator<Item = usize> + '_ {
        self.structure_positions
            .iter()
            .copied()
            .take_while(move |position| *position < end)
    }

    /// Sealed per-actor arrival bounds. The ordinal is an exclusive prefix bound.
    pub(crate) fn arrival_coordinate_bounds(&self) -> impl Iterator<Item = (&S::ActorId, u64)> {
        self.arrival_positions
            .iter()
            .map(|(actor, positions)| (actor, positions.all.end()))
    }

    pub(crate) fn arrival_positions_since(
        &self,
        actor: &S::ActorId,
        from: u64,
    ) -> impl Iterator<Item = usize> + '_ {
        self.arrival_positions
            .get(actor)
            .into_iter()
            .flat_map(move |positions| positions.all.since(from))
    }

    pub(crate) fn emission_positions_between(
        &self,
        producer: &S::Producer,
        from: u64,
        end: u64,
    ) -> impl Iterator<Item = usize> + '_ {
        self.emission_positions
            .get(producer)
            .into_iter()
            .flat_map(move |positions| positions.all.coordinates_since(from))
            .take_while(move |(cause, _)| *cause < end)
            .map(|(_, position)| position)
    }

    pub(crate) fn port_count(&self) -> usize {
        self.emission_positions
            .values()
            .chain(self.arrival_positions.values())
            .map(|column| column.ports.len())
            .sum()
    }

    pub(crate) fn outlet_heads_before(
        &self,
        producer: &S::Producer,
        through: u64,
    ) -> impl Iterator<Item = (u64, usize)> + '_ {
        self.outlet_heads_by_port_before(producer, through)
            .map(|(_, head)| head)
    }

    pub(crate) fn outlet_heads_by_port_before(
        &self,
        producer: &S::Producer,
        through: u64,
    ) -> impl Iterator<Item = (&PortId, (u64, usize))> + '_ {
        self.emission_positions
            .get(producer)
            .into_iter()
            .flat_map(|column| column.ports.iter())
            .filter_map(move |(port, positions)| {
                positions.last_before(through).map(|head| (port, head))
            })
    }

    pub(crate) fn inlet_head_before(
        &self,
        actor: &S::ActorId,
        port: &PortId,
        through: u64,
    ) -> Option<usize> {
        self.arrival_positions
            .get(actor)?
            .ports
            .get(port)?
            .last_before(through)
            .map(|(_, at)| at)
    }

    pub(crate) fn emission_first_cause(&self, producer: &S::Producer) -> Option<u64> {
        self.emission_positions
            .get(producer)
            .and_then(|column| column.all.first())
    }

    pub(crate) fn arrival_first_ordinal(&self, actor: &S::ActorId) -> Option<u64> {
        self.arrival_positions
            .get(actor)
            .and_then(|column| column.all.first())
    }

    pub(crate) fn display_coordinate_bounds(&self) -> impl Iterator<Item = (&S::Producer, u64)> {
        self.display_positions
            .iter()
            .map(|((actor, _), positions)| (actor, positions.end()))
    }

    pub(crate) fn display_positions_since(
        &self,
        actor: &S::Producer,
        from: u64,
    ) -> impl Iterator<Item = usize> + '_ {
        let actor = actor.clone();
        self.display_positions
            .iter()
            .filter(move |((producer, _), _)| producer == &actor)
            .flat_map(move |(_, positions)| positions.since(from))
    }

    pub(crate) fn recorded_display_keys(&self) -> impl Iterator<Item = &S::DisplayKey> {
        self.display_positions.keys().map(|(_, key)| key)
    }

    pub(crate) fn lifecycle_positions_of(
        &self,
        kind: &S::ObservationKindKey,
    ) -> impl Iterator<Item = usize> + '_ {
        self.lifecycle_positions_since(kind, 0)
    }

    pub(crate) fn lifecycle_positions_since(
        &self,
        kind: &S::ObservationKindKey,
        from: u64,
    ) -> impl Iterator<Item = usize> + '_ {
        self.lifecycle_positions
            .get(kind)
            .into_iter()
            .flat_map(move |positions| positions.since(from))
    }
}
