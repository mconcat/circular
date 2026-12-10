use crate::{
    EncodedPayload, MemoryStore, ProductJournalReader, ProductRowCodec, ProductStore, Record,
    RecordRow, RecordRowCodec as _, SqliteJournal, SqliteJournalError, StoredRow, SurfaceSequence,
};
use circular_core::RevisionEpochId;
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};

type Actor = <ProductStore as crate::StoreSchema>::ActorId;
type Producer = <ProductStore as crate::manifest::ManifestSchema>::Producer;
type DisplayKey = <ProductStore as crate::StoreSchema>::DisplayKey;
type KindKey = <ProductStore as crate::StoreSchema>::ObservationKindKey;

const MAX_POOLED_READERS: usize = 4;
type PrefixHandle = (SqliteJournal, ProductJournalReader);
type PrefixPool = Mutex<Option<Vec<PrefixHandle>>>;

#[derive(Default)]
struct PathReadState {
    pools: Vec<Weak<PrefixPool>>,
    writers: usize,
    active_leases: usize,
    finalize_standalone: bool,
}

struct PathReaders {
    path: PathBuf,
    state: Mutex<PathReadState>,
}

type ReadPaths = BTreeMap<PathBuf, Weak<PathReaders>>;

fn read_paths() -> MutexGuard<'static, ReadPaths> {
    static PATHS: OnceLock<Mutex<ReadPaths>> = OnceLock::new();
    PATHS
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

impl PathReaders {
    fn for_path(path: &Path) -> Arc<Self> {
        let path = path.canonicalize().unwrap_or_else(|_| path.to_owned());
        let mut paths = read_paths();
        if let Some(readers) = paths.get(&path).and_then(Weak::upgrade) {
            return readers;
        }
        let readers = Arc::new(Self {
            path,
            state: Mutex::default(),
        });
        paths.insert(readers.path.clone(), Arc::downgrade(&readers));
        readers
    }

    fn state(&self) -> MutexGuard<'_, PathReadState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn finalize_if_idle(&self, state: &mut PathReadState) {
        if state.writers == 0 && state.active_leases == 0 && state.finalize_standalone {
            state.finalize_standalone = !SqliteJournal::finalize_standalone_file(&self.path);
        }
    }
}

impl Drop for PathReaders {
    fn drop(&mut self) {
        let mut paths = read_paths();
        if paths
            .get(&self.path)
            .is_some_and(|path| std::ptr::eq(path.as_ptr(), self))
        {
            paths.remove(&self.path);
        }
    }
}

/// Registered before enabling WAL and released after the SQLite connection closes.
pub(crate) struct PrefixWriter(Arc<PathReaders>);

impl PrefixWriter {
    pub(crate) fn open(path: &Path) -> Self {
        let readers = PathReaders::for_path(path);
        let mut state = readers.state();
        state.writers += 1;
        state.finalize_standalone = false;
        drop(state);
        Self(readers)
    }

    pub(crate) fn closing(&self, make_standalone: impl FnOnce() -> bool) {
        let mut state = self.0.state();
        for pool in state.pools.drain(..).filter_map(|pool| pool.upgrade()) {
            *pool.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
        state.finalize_standalone =
            state.writers > 1 || state.active_leases > 0 || !make_standalone();
    }
}

impl Drop for PrefixWriter {
    fn drop(&mut self) {
        let mut state = self.0.state();
        state.writers -= 1;
        self.0.finalize_if_idle(&mut state);
    }
}

/// Reusable read-only SQLite handles for `[0..origin)` prefix reads.
#[derive(Clone)]
pub struct PrefixSource {
    readers: Arc<PathReaders>,
    namespace: Arc<str>,
    pool: Arc<PrefixPool>,
}

impl std::fmt::Debug for PrefixSource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PrefixSource")
            .field("path", &self.readers.path)
            .field("namespace", &self.namespace)
            .finish()
    }
}

struct PrefixLease {
    readers: Arc<PathReaders>,
    pool: Arc<PrefixPool>,
    handle: Option<PrefixHandle>,
}

impl PrefixLease {
    fn journal(&self) -> &SqliteJournal {
        &self.handle.as_ref().expect("leased prefix handle").0
    }

    fn split_mut(&mut self) -> (&SqliteJournal, &mut ProductJournalReader) {
        let (journal, reader) = self.handle.as_mut().expect("leased prefix handle");
        (journal, reader)
    }
}

impl Drop for PrefixLease {
    fn drop(&mut self) {
        let mut state = self.readers.state();
        if let Some((journal, mut reader)) = self.handle.take()
            && !state.finalize_standalone
        {
            let mut pool = self.pool.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(idle) = pool.as_mut()
                && idle.len() < MAX_POOLED_READERS
            {
                reader.clear_transient_cache();
                idle.push((journal, reader));
            }
        }
        state.active_leases -= 1;
        self.readers.finalize_if_idle(&mut state);
    }
}

impl PrefixSource {
    #[must_use]
    pub fn new(path: Arc<PathBuf>, namespace: impl Into<Arc<str>>) -> Self {
        let readers = PathReaders::for_path(&path);
        let pool = Arc::new(PrefixPool::new(Some(Vec::new())));
        let mut state = readers.state();
        state.pools.retain(|pool| pool.strong_count() > 0);
        state.pools.push(Arc::downgrade(&pool));
        drop(state);
        Self {
            readers,
            namespace: namespace.into(),
            pool,
        }
    }

    fn lease(&self) -> Result<PrefixLease, SqliteJournalError> {
        let handle = {
            let mut state = self.readers.state();
            state.active_leases += 1;
            self.pool
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_mut()
                .and_then(Vec::pop)
        };
        let mut lease = PrefixLease {
            pool: self.pool.clone(),
            readers: self.readers.clone(),
            handle,
        };
        if lease.handle.is_none() {
            lease.handle = Some((
                SqliteJournal::open_read_only_namespace(&self.readers.path, &self.namespace)?,
                ProductJournalReader::default(),
            ));
        }
        Ok(lease)
    }
}

#[derive(Clone, Debug)]
pub struct JournalView {
    source: Option<PrefixSource>,
    tail: Arc<MemoryStore<ProductStore>>,
}

enum ViewRowInner<'a> {
    Tail(RecordRow<'a, ProductStore>),
    Prefix {
        commit: u64,
        encoded: Option<EncodedPayload>,
        record: Record<ProductStore>,
    },
}

pub struct ViewRow<'a> {
    position: usize,
    inner: ViewRowInner<'a>,
}

impl<'a> ViewRow<'a> {
    fn from_prefix(position: usize, commit: u64, row: crate::EncodedRow<ProductStore>) -> Self {
        let (record, bytes) = row.into_parts();
        let encoded = bytes.or_else(|| ProductRowCodec.encode(&record));
        Self {
            position,
            inner: ViewRowInner::Prefix {
                commit,
                encoded,
                record,
            },
        }
    }

    #[must_use]
    pub const fn position(&self) -> usize {
        self.position
    }

    #[must_use]
    pub fn commit(&self) -> u64 {
        match &self.inner {
            ViewRowInner::Tail(row) => row.commit(),
            ViewRowInner::Prefix { commit, .. } => *commit,
        }
    }

    #[must_use]
    pub fn stored(&self) -> StoredRow<'_, ProductStore> {
        match &self.inner {
            ViewRowInner::Tail(row) => row.stored(),
            ViewRowInner::Prefix {
                encoded: Some(bytes),
                ..
            } => StoredRow::Encoded(bytes),
            ViewRowInner::Prefix {
                encoded: None,
                record,
                ..
            } => StoredRow::Decoded(record),
        }
    }

    #[must_use]
    pub fn record(&self) -> Cow<'_, Record<ProductStore>> {
        match &self.inner {
            ViewRowInner::Tail(row) => row.record(),
            ViewRowInner::Prefix { record, .. } => {
                #[cfg(feature = "test-support")]
                crate::read_measurement::record_row();
                Cow::Borrowed(record)
            }
        }
    }

    #[must_use]
    pub fn into_record(self) -> Cow<'a, Record<ProductStore>> {
        match self.inner {
            ViewRowInner::Tail(row) => row.record(),
            ViewRowInner::Prefix { record, .. } => {
                #[cfg(feature = "test-support")]
                crate::read_measurement::record_row();
                Cow::Owned(record)
            }
        }
    }
}

const PREFIX_INITIAL_BATCH_SIZE: u64 = 256;
const PREFIX_BATCH_SIZE: u64 = 256;
const MAX_RECENT_EMISSIONS: usize = 512;

pub struct ViewRows<'a> {
    view: &'a JournalView,
    next: usize,
    end: usize,
    first_batch: bool,
    prefix_lease: Option<PrefixLease>,
    forward_reader: Option<ProductJournalReader>,
    recent_emissions: std::collections::HashMap<
        (Producer, circular_core::Sequence),
        ((u64, u32), EncodedPayload),
    >,
    prefix_ready: std::collections::VecDeque<Result<ViewRow<'a>, SqliteJournalError>>,
    tail: Option<crate::RowIter<'a, ProductStore>>,
}

impl<'a> ViewRows<'a> {
    fn fill_prefix_batch(&mut self, origin: usize) {
        let position = self.next;
        if self.prefix_lease.is_none() {
            let Some(source) = &self.view.source else {
                self.prefix_ready.push_back(Err(SqliteJournalError::Integrity {
                    detail: format!(
                        "journal position {position} precedes origin {origin} without a prefix source"
                    ),
                }));
                return;
            };
            match source.lease() {
                Ok(lease) => self.prefix_lease = Some(lease),
                Err(error) => {
                    self.prefix_ready.push_back(Err(error));
                    return;
                }
            }
        }
        let step = if self.first_batch {
            self.first_batch = false;
            PREFIX_INITIAL_BATCH_SIZE
        } else {
            PREFIX_BATCH_SIZE
        };
        let batch_end = (position as u64 + step)
            .min(origin as u64)
            .min(self.end as u64);
        let expected_len = (batch_end - position as u64) as usize;
        let (batch, row_error) = {
            let lease = self.prefix_lease.as_ref().expect("leased prefix handle");
            match lease
                .journal()
                .ordinal_addresses_between(position as u64, batch_end)
            {
                Ok(result) => result,
                Err(error) => {
                    self.prefix_ready.push_back(Err(error));
                    return;
                }
            }
        };
        let valid = batch
            .iter()
            .enumerate()
            .take_while(|(idx, (ord, _, _))| *ord == position as u64 + *idx as u64)
            .count();
        let gap = if valid < batch.len() {
            Some(SqliteJournalError::Integrity {
                detail: format!("missing indexed ordinal at position {}", position + valid),
            })
        } else if valid != expected_len {
            row_error.or_else(|| {
                Some(SqliteJournalError::Integrity {
                    detail: format!("missing indexed ordinal at position {}", position + valid),
                })
            })
        } else {
            None
        };
        let batch = &batch[..valid];
        if batch.is_empty() {
            self.prefix_ready
                .push_back(Err(gap.expect("nonempty prefix range")));
            return;
        }

        let min_seq = batch.iter().map(|(_, s, _)| *s).min().expect("nonempty");
        let max_seq = batch.iter().map(|(_, s, _)| *s).max().expect("nonempty");
        let mut wanted = std::collections::HashMap::<(u64, u32), usize>::with_capacity(batch.len());
        for (idx, &(_, seq, op)) in batch.iter().enumerate() {
            wanted.insert((seq, op), idx);
        }
        let mut slots: Vec<Option<ViewRow<'a>>> = (0..batch.len()).map(|_| None).collect();
        let forward_reader = self
            .forward_reader
            .get_or_insert_with(ProductJournalReader::default);
        let recent_emissions = &mut self.recent_emissions;
        let (journal, point_reader) = self
            .prefix_lease
            .as_mut()
            .expect("leased prefix handle")
            .split_mut();
        let streamed: Result<(), SqliteJournalError> = (|| {
            let inner = journal.visit_namespace_inclusive(min_seq, max_seq, |seq, bytes| {
                let tx = forward_reader.read_at(journal, seq, bytes)?;
                let rows = crate::ArrivalProjection::new()
                    .project_positions(&tx)
                    .map_err(|rej| crate::ProductJournalCodec.projection_error_at(seq, &tx, rej))?;
                for (op, mut row) in rows {
                    if let Record::Boundary(boundary) = row.record()
                        && let crate::BoundaryFact::EmissionBody { payload, .. } = boundary.fact()
                    {
                        if recent_emissions.len() >= MAX_RECENT_EMISSIONS {
                            recent_emissions.clear();
                        }
                        let at = boundary.header().at();
                        recent_emissions.insert(
                            (at.producer().clone(), at.sequence()),
                            ((seq, op), payload.clone()),
                        );
                    }
                    if let Some(&slot_idx) = wanted.get(&(seq, op)) {
                        crate::product_journal::resolve_emitted_body(
                            &mut row,
                            |producer, emission| {
                                if let Some((address, found)) =
                                    recent_emissions.get(&(producer.clone(), emission))
                                    && *address < (seq, op)
                                {
                                    return Ok(Some(found.clone()));
                                }
                                point_reader.emission_body_before(
                                    journal,
                                    producer,
                                    emission,
                                    (seq, op),
                                )
                            },
                        )?;
                        slots[slot_idx] = Some(ViewRow::from_prefix(position + slot_idx, seq, row));
                    }
                }
                Ok::<_, SqliteJournalError>(())
            })?;
            inner?;
            if slots.iter().any(Option::is_none) {
                return Err(SqliteJournalError::Integrity {
                    detail: "indexed ordinal address missing from streamed commit range".into(),
                });
            }
            Ok(())
        })();

        for row in slots.into_iter().map_while(|row| row) {
            self.prefix_ready.push_back(Ok(row));
        }
        if let Some(error) = streamed.err().or(gap) {
            self.prefix_ready.push_back(Err(error));
        }
    }
}

impl<'a> Iterator for ViewRows<'a> {
    type Item = Result<ViewRow<'a>, SqliteJournalError>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.next >= self.end {
            return None;
        }
        let position = self.next;
        let origin = self.view.origin();
        if position < origin {
            if self.prefix_ready.is_empty() {
                self.fill_prefix_batch(origin);
                if self.prefix_ready.back().is_some_and(Result::is_err)
                    || self.prefix_ready.len() == origin.min(self.end) - position
                {
                    self.prefix_lease.take();
                }
            }
            let item = self.prefix_ready.pop_front()?;
            if item.is_ok() {
                self.next += 1;
            } else {
                self.next = self.end;
            }
            return Some(item);
        }

        self.next += 1;
        if self.tail.is_none() {
            let records = self.view.tail.records();
            let tail_start = (position - origin).min(records.len());
            let tail_end = (self.end - origin).min(records.len());
            self.tail = Some(records.slice(tail_start..tail_end).rows());
        }
        let row = self.tail.as_mut().and_then(Iterator::next)?;
        Some(Ok(ViewRow {
            position,
            inner: ViewRowInner::Tail(row),
        }))
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        let upper = self.end.saturating_sub(self.next);
        (usize::from(upper > 0), Some(upper))
    }
}

static PLACEHOLDER_TAIL: std::sync::OnceLock<Arc<MemoryStore<ProductStore>>> =
    std::sync::OnceLock::new();

impl JournalView {
    /// Unpopulated placeholder view carrying zero retained records.
    #[must_use]
    pub fn empty_placeholder() -> Self {
        let tail = PLACEHOLDER_TAIL
            .get_or_init(|| {
                let one = std::num::NonZeroUsize::new(1).expect("nonzero");
                Arc::new(MemoryStore::new(
                    crate::PagePolicy::new(one, one).expect("valid page policy"),
                ))
            })
            .clone();
        Self { source: None, tail }
    }

    #[must_use]
    pub fn is_placeholder(&self) -> bool {
        PLACEHOLDER_TAIL
            .get()
            .is_some_and(|placeholder| Arc::ptr_eq(&self.tail, placeholder))
    }

    #[must_use]
    pub const fn memory(tail: Arc<MemoryStore<ProductStore>>) -> Self {
        Self { source: None, tail }
    }

    #[must_use]
    pub const fn split(source: PrefixSource, tail: Arc<MemoryStore<ProductStore>>) -> Self {
        Self {
            source: Some(source),
            tail,
        }
    }

    #[must_use]
    pub const fn tail(&self) -> &Arc<MemoryStore<ProductStore>> {
        &self.tail
    }

    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn records(&self) -> &crate::RecordSegments<ProductStore> {
        self.tail.records()
    }

    #[cfg(feature = "test-support")]
    pub fn query(
        &self,
        query: &crate::Query<ProductStore>,
    ) -> Result<crate::Page<ProductStore>, crate::StoreError<ProductStore>> {
        use crate::Store as _;
        if self.origin() == 0 {
            return self.tail.query(query);
        }
        let page = std::num::NonZeroUsize::new(64).unwrap();
        let mut full = MemoryStore::new(crate::PagePolicy::new(page, page).unwrap());
        let rows: Vec<_> = self
            .all_rows()
            .map_err(|_| crate::StoreError::Cursor(crate::CursorRejection::DifferentStore))?
            .filter_map(|r| r.ok().map(|v| v.into_record().into_owned()))
            .collect();
        if !rows.is_empty() {
            let _ = full.append(crate::AppendBatch::try_new(rows).unwrap());
            if let Some(last_sealed) = self.sealed_end().checked_sub(1) {
                full.seal_through(SurfaceSequence::from_index(last_sealed));
            }
        }
        full.query(query)
    }

    pub fn memory_mut(&mut self) -> Option<&mut MemoryStore<ProductStore>> {
        if self.origin() > 0 {
            return None;
        }
        self.source = None;
        Some(Arc::make_mut(&mut self.tail))
    }

    #[must_use]
    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.tail, &other.tail)
    }

    #[must_use]
    pub fn origin(&self) -> usize {
        self.tail.origin()
    }

    pub fn start(&self) -> Result<usize, SqliteJournalError> {
        Ok(0)
    }

    #[must_use]
    pub fn end(&self) -> usize {
        self.origin() + self.tail.records().len()
    }

    #[must_use]
    pub fn sealed_end(&self) -> usize {
        self.origin() + self.tail.sealed_records().len()
    }

    pub fn is_empty(&self) -> Result<bool, String> {
        Ok(self.start()? == self.end())
    }

    pub fn ordinal(&self, position: usize) -> Result<SurfaceSequence, String> {
        let start = self.start()?;
        let index = position
            .checked_sub(start)
            .ok_or("position precedes the journal")?;
        Ok(SurfaceSequence::from_index(index))
    }

    #[must_use]
    pub fn surface_mark(&self) -> SurfaceSequence {
        SurfaceSequence::from_index(self.end())
    }

    fn prefix_lease(&self) -> Result<PrefixLease, SqliteJournalError> {
        let source = self
            .source
            .as_ref()
            .ok_or_else(|| SqliteJournalError::Integrity {
                detail: "journal view has a nonzero origin without a prefix source".into(),
            })?;
        source.lease()
    }

    pub fn record_row(&self, position: usize) -> Result<ViewRow<'_>, SqliteJournalError> {
        let origin = self.origin();
        if position < origin {
            let mut lease = self.prefix_lease()?;
            let (sequence, operation, _) = lease
                .journal()
                .ordinal_address(position as u64)?
                .ok_or_else(|| SqliteJournalError::Integrity {
                    detail: format!("journal position {position} is absent from circular_ordinals"),
                })?;
            let (journal, reader) = lease.split_mut();
            let row = reader.read_record_at(journal, sequence, operation)?;
            return Ok(ViewRow::from_prefix(position, sequence, row));
        }
        let local = position - origin;
        if local >= self.tail.records().len() {
            return Err(SqliteJournalError::Integrity {
                detail: format!("journal position {position} is beyond the view"),
            });
        }
        Ok(ViewRow {
            position,
            inner: ViewRowInner::Tail(self.tail.records().record_row(local)),
        })
    }

    pub fn row(&self, position: usize) -> Result<Cow<'_, Record<ProductStore>>, String> {
        self.record_row(position)
            .map(ViewRow::into_record)
            .map_err(String::from)
    }

    pub fn row_commit(&self, position: usize) -> Result<u64, SqliteJournalError> {
        let origin = self.origin();
        if position < origin {
            let lease = self.prefix_lease()?;
            let (sequence, _, _) = lease
                .journal()
                .ordinal_address(position as u64)?
                .ok_or_else(|| SqliteJournalError::Integrity {
                    detail: format!("journal position {position} is absent from circular_ordinals"),
                })?;
            return Ok(sequence);
        }
        let local = position - origin;
        if local >= self.tail.records().len() {
            return Err(SqliteJournalError::Integrity {
                detail: format!("journal position {position} is beyond the view"),
            });
        }
        Ok(self.tail.records().row_commit(local))
    }

    pub fn row_revision(&self, position: usize) -> Result<Option<RevisionEpochId>, String> {
        let origin = self.origin();
        if position < origin {
            let lease = self.prefix_lease().map_err(String::from)?;
            let Some((_, _, revision)) = lease
                .journal()
                .ordinal_address(position as u64)
                .map_err(String::from)?
            else {
                return Ok(None);
            };
            return Ok(Some(RevisionEpochId::new(revision)));
        }
        let local = position - origin;
        if local >= self.tail.records().len() {
            return Ok(None);
        }
        Ok(self.tail.records().row_revision(local))
    }

    #[must_use]
    pub fn rows(&self, range: std::ops::Range<usize>) -> ViewRows<'_> {
        ViewRows {
            view: self,
            next: range.start,
            end: range.end.min(self.end()),
            first_batch: true,
            prefix_lease: None,
            forward_reader: None,
            recent_emissions: std::collections::HashMap::new(),
            prefix_ready: std::collections::VecDeque::new(),
            tail: None,
        }
    }

    pub fn all_rows(&self) -> Result<ViewRows<'_>, String> {
        Ok(self.rows(self.start()?..self.end()))
    }

    pub fn sealed_rows(&self) -> Result<ViewRows<'_>, String> {
        Ok(self.rows(self.start()?..self.sealed_end()))
    }

    fn translate_tail(&self, local: usize) -> usize {
        self.origin() + local
    }

    pub fn arrival_coordinate_bounds(&self) -> Result<Vec<(Actor, u64)>, String> {
        let mut ends = std::collections::BTreeMap::<Actor, u64>::new();
        let origin = self.origin();
        if origin > 0 {
            let lease = self.prefix_lease().map_err(String::from)?;
            for (actor, end) in lease
                .journal()
                .arrival_bounds_before(origin as u64)
                .map_err(String::from)?
            {
                let slot = ends.entry(actor).or_default();
                *slot = (*slot).max(end);
            }
        }
        for (actor, end) in self.tail.arrival_coordinate_bounds() {
            let slot = ends.entry(actor.clone()).or_default();
            *slot = (*slot).max(end);
        }
        Ok(ends.into_iter().collect())
    }

    pub fn arrival_positions_since(&self, actor: &Actor, from: u64) -> Result<Vec<usize>, String> {
        let mut positions = Vec::new();
        let origin = self.origin();
        if origin > 0
            && self
                .tail
                .arrival_first_ordinal(actor)
                .is_none_or(|first_tail| from < first_tail)
        {
            let lease = self.prefix_lease().map_err(String::from)?;
            positions.extend(
                lease
                    .journal()
                    .arrival_positions_since_before(actor, from, origin as u64)
                    .map_err(String::from)?,
            );
        }
        positions.extend(
            self.tail
                .arrival_positions_since(actor, from)
                .map(|local| self.translate_tail(local)),
        );
        Ok(positions)
    }

    pub fn emission_positions_between(
        &self,
        producer: &Producer,
        from: u64,
        end: u64,
    ) -> Result<Vec<usize>, String> {
        let mut positions = Vec::new();
        let origin = self.origin();
        if origin > 0
            && self
                .tail
                .emission_first_cause(producer)
                .is_none_or(|first_tail| from <= first_tail)
        {
            let lease = self.prefix_lease().map_err(String::from)?;
            positions.extend(
                lease
                    .journal()
                    .emission_positions_between_before(producer, from, end, origin as u64)
                    .map_err(String::from)?,
            );
        }
        positions.extend(
            self.tail
                .emission_positions_between(producer, from, end)
                .map(|local| self.translate_tail(local)),
        );
        Ok(positions)
    }

    /// Last sealed emission on each outlet whose cause is below the exclusive cut.
    pub fn outlet_heads_before(
        &self,
        producer: &Producer,
        through: u64,
    ) -> Result<impl Iterator<Item = (u64, usize)>, String> {
        let origin = self.origin();
        let mut merged = if origin > 0 {
            self.prefix_lease().and_then(|lease| {
                lease
                    .journal()
                    .outlet_heads_by_port_before(producer, through, origin as u64)
            })?
        } else {
            std::collections::BTreeMap::new()
        };
        for (port, (cause, local)) in self.tail.outlet_heads_by_port_before(producer, through) {
            merged.insert(
                port.as_str().as_bytes().to_vec(),
                (cause, self.translate_tail(local)),
            );
        }
        Ok(merged.into_values())
    }

    /// Last sealed arrival on this inlet below the exclusive cut.
    pub fn inlet_head_before(
        &self,
        actor: &Actor,
        port: &circular_core::PortId,
        through: u64,
    ) -> Result<Option<usize>, String> {
        if let Some(local) = self.tail.inlet_head_before(actor, port, through) {
            return Ok(Some(self.translate_tail(local)));
        }
        let origin = self.origin();
        if origin > 0 {
            return Ok(self.prefix_lease()?.journal().inlet_head_before_origin(
                actor,
                port,
                through,
                origin as u64,
            )?);
        }
        Ok(None)
    }

    pub fn first_arrival_position(
        &self,
        actor: &Actor,
        from: u64,
    ) -> Result<Option<usize>, String> {
        let origin = self.origin();
        if origin > 0
            && self
                .tail
                .arrival_first_ordinal(actor)
                .is_none_or(|first_tail| from < first_tail)
        {
            let lease = self.prefix_lease().map_err(String::from)?;
            if let Some(pos) = lease
                .journal()
                .first_arrival_position_before(actor, from, origin as u64)
                .map_err(String::from)?
            {
                return Ok(Some(pos));
            }
        }
        Ok(self
            .tail
            .arrival_positions_since(actor, from)
            .next()
            .map(|local| self.translate_tail(local)))
    }

    pub fn display_coordinate_bounds(&self) -> Result<Vec<(Producer, u64)>, String> {
        let mut ends = std::collections::BTreeMap::<Producer, u64>::new();
        let origin = self.origin();
        if origin > 0 {
            let lease = self.prefix_lease().map_err(String::from)?;
            for (actor, end) in lease
                .journal()
                .display_bounds_before(origin as u64)
                .map_err(String::from)?
            {
                let slot = ends.entry(actor).or_default();
                *slot = (*slot).max(end);
            }
        }
        for (actor, end) in self.tail.display_coordinate_bounds() {
            let slot = ends.entry(actor.clone()).or_default();
            *slot = (*slot).max(end);
        }
        Ok(ends.into_iter().collect())
    }

    pub fn display_positions_since(
        &self,
        actor: &Producer,
        from: u64,
    ) -> Result<Vec<usize>, String> {
        let mut positions = Vec::new();
        let origin = self.origin();
        if origin > 0 {
            let lease = self.prefix_lease().map_err(String::from)?;
            positions.extend(
                lease
                    .journal()
                    .display_positions_since_before(actor, from, origin as u64)
                    .map_err(String::from)?,
            );
        }
        positions.extend(
            self.tail
                .display_positions_since(actor, from)
                .map(|local| self.translate_tail(local)),
        );
        Ok(positions)
    }

    pub fn recorded_display_keys(&self) -> Result<std::collections::BTreeSet<DisplayKey>, String> {
        let origin = self.origin();
        let mut keys = if origin > 0 {
            let lease = self.prefix_lease().map_err(String::from)?;
            lease
                .journal()
                .recorded_display_keys_before(origin as u64)
                .map_err(String::from)?
        } else {
            std::collections::BTreeSet::new()
        };
        keys.extend(self.tail.recorded_display_keys().cloned());
        Ok(keys)
    }

    pub fn lifecycle_positions_of(&self, kind: &KindKey) -> Result<Vec<usize>, String> {
        let mut positions = Vec::new();
        let origin = self.origin();
        if origin > 0 {
            let lease = self.prefix_lease().map_err(String::from)?;
            positions.extend(
                lease
                    .journal()
                    .lifecycle_positions_of_before(*kind, origin as u64)
                    .map_err(String::from)?,
            );
        }
        positions.extend(
            self.tail
                .lifecycle_positions_of(kind)
                .map(|local| self.translate_tail(local)),
        );
        Ok(positions)
    }

    pub fn first_lifecycle_position(
        &self,
        kind: &KindKey,
        from: usize,
    ) -> Result<Option<usize>, String> {
        let origin = self.origin();
        if from < origin {
            let lease = self.prefix_lease().map_err(String::from)?;
            if let Some(pos) = lease
                .journal()
                .first_lifecycle_position_before(*kind, from as u64, origin as u64)
                .map_err(String::from)?
            {
                return Ok(Some(pos));
            }
        }
        Ok(self
            .tail
            .lifecycle_positions_since(kind, from.saturating_sub(origin))
            .next()
            .map(|local| self.translate_tail(local)))
    }

    pub fn sealed_structure_positions(&self) -> Result<Vec<usize>, String> {
        let mut positions = Vec::new();
        let origin = self.origin();
        let sealed_end = self.sealed_end();
        let prefix_end = origin.min(sealed_end);
        if prefix_end > 0 {
            let lease = self.prefix_lease().map_err(String::from)?;
            positions.extend(
                lease
                    .journal()
                    .structure_positions_before(prefix_end as u64)
                    .map_err(String::from)?,
            );
        }
        positions.extend(
            self.tail
                .sealed_structure_positions()
                .map(|local| self.translate_tail(local)),
        );
        Ok(positions)
    }

    pub fn sealed_structure_count(&self) -> Result<usize, String> {
        let origin = self.origin();
        let sealed_end = self.sealed_end();
        let prefix_end = origin.min(sealed_end);
        let prefix_count = if prefix_end > 0 {
            let lease = self.prefix_lease().map_err(String::from)?;
            lease
                .journal()
                .structure_count_before(prefix_end as u64)
                .map_err(String::from)?
        } else {
            0
        };
        Ok(prefix_count + self.tail.sealed_structure_count())
    }

    #[must_use]
    pub fn applied_through(&self) -> u64 {
        self.tail.applied_through()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ArrivalBody, ArrivalOrigin, BoundaryRecord, PagePolicy, RecordOrigin,
        commit_fixture_transactions,
    };
    use circular_core::{
        ArrivalIndex, EncodedPayload, Hlc, LogicalCounter, PayloadVersionTag, PortId,
        RecordedInstant, Sequence, Stamp, Tick,
    };
    use circular_runtime::{Name, NamedActorId, ScopeId};
    use std::num::NonZeroUsize;

    fn sample_arrival(index: u64) -> Record<ProductStore> {
        let named = NamedActorId::new(ScopeId::root(), Name::from_normalized("worker"));
        let at = Stamp::from_event_producer_at(
            Hlc::new(Tick::new(index + 1), LogicalCounter::new(0)),
            named.clone(),
            Sequence::new(index).unwrap(),
            RevisionEpochId::new(1),
        );
        Record::Boundary(BoundaryRecord::arrival(
            named.as_actor_id(),
            at,
            RecordOrigin::Stream,
            ArrivalOrigin::ExternalInject {
                origin: EncodedPayload::new(PayloadVersionTag::FIRST, &index.to_be_bytes()),
            },
            ArrivalBody::Owned(EncodedPayload::new(
                PayloadVersionTag::FIRST,
                &index.to_be_bytes(),
            )),
            ArrivalIndex::new(index),
            Box::new([]),
            RecordedInstant::from_millis(index + 1),
            Some(PortId::try_new("in").unwrap()),
        ))
    }

    fn build_split_fixture(
        label: &str,
    ) -> (
        circular_testkit::temp::StateDir,
        Arc<PathBuf>,
        Arc<MemoryStore<ProductStore>>,
    ) {
        let dir = circular_testkit::temp::StateDir::new(label);
        let path = Arc::new(dir.path().join("journal.sqlite3"));
        let mut journal = SqliteJournal::open_namespace(&*path, "runtime-arrivals").unwrap();
        let mut store = MemoryStore::new(
            PagePolicy::new(
                NonZeroUsize::new(64).unwrap(),
                NonZeroUsize::new(64 * 1024).unwrap(),
            )
            .unwrap(),
        );
        store.note_prior_manifest();
        let mut next_key = 0;
        let txs = (0..5).map(|n| vec![sample_arrival(n)]).collect();
        commit_fixture_transactions(&mut journal, &mut store, &mut next_key, txs).unwrap();
        store.seal_all();
        store.roll_origin_to(4);
        (dir, path, Arc::new(store))
    }

    #[test]
    fn emissions_from_one_arrival_survive_a_split_between_outlets() {
        let dir = circular_testkit::temp::StateDir::new("split-emission-cause");
        let path = Arc::new(dir.path().join("journal.sqlite3"));
        let mut journal = SqliteJournal::open_namespace(&*path, "runtime-arrivals").unwrap();
        let page = NonZeroUsize::new(64).unwrap();
        let mut store = MemoryStore::new(PagePolicy::new(page, page).unwrap());
        store.note_prior_manifest();
        let actor = NamedActorId::new(ScopeId::root(), Name::from_normalized("worker"));
        let emissions = ["left", "right"]
            .into_iter()
            .enumerate()
            .map(|(index, port)| {
                let stamp = Stamp::from_event_producer_at(
                    Hlc::new(Tick::new(2 + index as u64), LogicalCounter::new(0)),
                    actor.clone(),
                    Sequence::new(index as u64).unwrap(),
                    RevisionEpochId::new(1),
                );
                Record::Boundary(BoundaryRecord::emission_body(
                    stamp,
                    RecordOrigin::Stream,
                    crate::EmissionFact {
                        result: circular_runtime::EnvelopeResult::Ok,
                        port: PortId::try_new(port).unwrap(),
                        cause: ArrivalIndex::new(0),
                        observed_at: RecordedInstant::from_millis(2),
                        payload: EncodedPayload::new(PayloadVersionTag::FIRST, port.as_bytes()),
                    },
                ))
            })
            .collect();
        commit_fixture_transactions(
            &mut journal,
            &mut store,
            &mut 0,
            vec![vec![sample_arrival(0)], emissions],
        )
        .unwrap();
        store.seal_all();
        store.roll_origin_to(2);
        assert_eq!(store.origin(), 2);
        let view = JournalView::split(PrefixSource::new(path, "runtime-arrivals"), Arc::new(store));
        assert_eq!(
            view.emission_positions_between(&actor.as_actor_id(), 0, 1)
                .unwrap(),
            vec![1, 2]
        );
    }

    fn assert_size_hint_contract(mut iter: ViewRows<'_>) -> Vec<Result<usize, String>> {
        let mut hints = Vec::new();
        let mut items = Vec::new();
        loop {
            let (lower, upper) = iter.size_hint();
            let upper = upper.expect("bounded upper size_hint");
            assert!(lower <= upper, "lower {lower} > upper {upper}");
            hints.push((lower, upper));
            match iter.next() {
                Some(Ok(row)) => items.push(Ok(row.position())),
                Some(Err(err)) => items.push(Err(err.to_string())),
                None => break,
            }
        }
        assert_eq!(iter.size_hint(), (0, Some(0)));
        assert!(iter.next().is_none());
        let total = items.len();
        for (step, &(lower, upper)) in hints.iter().enumerate() {
            let remaining = total - step;
            assert!(
                lower <= remaining && remaining <= upper,
                "step={step} remaining={remaining} violated size_hint=({lower}, {upper})"
            );
        }
        items
    }

    #[test]
    fn view_rows_size_hint_holds_across_mid_range_errors_and_fusion() {
        let (_d1, p1, s1) = build_split_fixture("view-rows-hint-ok");
        let v1 = JournalView::split(PrefixSource::new(p1, "runtime-arrivals"), s1);
        assert_eq!(v1.rows(3..3).size_hint(), (0, Some(0)));
        let ok_items = assert_size_hint_contract(v1.rows(0..5));
        assert_eq!(ok_items, vec![Ok(0), Ok(1), Ok(2), Ok(3), Ok(4)]);

        let (_d2, p2, s2) = build_split_fixture("view-rows-hint-gap");
        rusqlite::Connection::open(&*p2)
            .unwrap()
            .execute("DELETE FROM circular_ordinals WHERE ordinal = 2", [])
            .unwrap();
        let v2 = JournalView::split(PrefixSource::new(p2, "runtime-arrivals"), s2);
        let gap_items = assert_size_hint_contract(v2.rows(0..5));
        assert_eq!(gap_items.len(), 3);
        assert_eq!(gap_items[0], Ok(0));
        assert_eq!(gap_items[1], Ok(1));
        assert!(gap_items[2].is_err());
        let collected: Vec<_> = v2.rows(0..5).collect();
        assert_eq!(collected.len(), 3);

        let (_d3, p3, s3) = build_split_fixture("view-rows-hint-corrupt");
        rusqlite::Connection::open(&*p3)
            .unwrap()
            .execute(
                "UPDATE circular_commits SET payload_sha256 = zeroblob(32) WHERE sequence = 3",
                [],
            )
            .unwrap();
        let v3 = JournalView::split(PrefixSource::new(p3, "runtime-arrivals"), s3);
        let corrupt_items = assert_size_hint_contract(v3.rows(0..5));
        assert_eq!(corrupt_items.len(), 3);
        assert_eq!(corrupt_items[0], Ok(0));
        assert_eq!(corrupt_items[1], Ok(1));
        assert!(corrupt_items[2].is_err());

        let v4 = JournalView {
            source: None,
            tail: v3.tail.clone(),
        };
        let missing_src_items = assert_size_hint_contract(v4.rows(0..5));
        assert_eq!(missing_src_items.len(), 1);
        assert!(missing_src_items[0].is_err());
    }
}
