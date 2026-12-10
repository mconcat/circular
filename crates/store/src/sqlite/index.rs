//! Column frame, observation selection, and approval addresses, and namespace metadata,
//! owned by the SQLite transaction.
//! No payload copies or actor routing handles live here.
use super::*;
use crate::RecordIdentityCodec;
use crate::column_codec::{APPEND, APPROVE_APPROVAL, OPEN_APPROVAL, SETTLE_APPROVAL};

/// Latest published row for each port.
pub(super) const PORT_HEAD_SCHEMA: &str = "CREATE TABLE circular_port_heads (
    namespace BLOB NOT NULL,
    actor BLOB NOT NULL,
    side INTEGER NOT NULL,
    port TEXT NOT NULL,
    sequence INTEGER NOT NULL,
    operation INTEGER NOT NULL,
    ordinal INTEGER NOT NULL,
    PRIMARY KEY(namespace, actor, side, port)
) WITHOUT ROWID;";

pub(super) const PREFIX_SCHEMA: &str = "
CREATE TABLE circular_commit_prefixes (
    namespace BLOB NOT NULL,
    sequence INTEGER NOT NULL,
    chain_sha256 BLOB NOT NULL CHECK(length(chain_sha256) = 32),
    PRIMARY KEY(namespace, sequence)
) WITHOUT ROWID;
CREATE UNIQUE INDEX circular_commit_prefixes_sequence ON circular_commit_prefixes(sequence);";

pub(super) fn chain_digest(previous: &[u8; 32], sequence: u64, checksum: &[u8; 32]) -> [u8; 32] {
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    digest.update(previous);
    digest.update(&sequence.to_le_bytes());
    digest.update(checksum);
    digest.finish().as_ref().try_into().expect("SHA-256 width")
}

pub(super) fn previous_chain(
    connection: &Connection,
    namespace: &[u8],
    sequence: u64,
) -> Result<[u8; 32], SqliteJournalError> {
    let previous: Option<[u8; 32]> = connection
        .prepare_cached(
            "SELECT p.chain_sha256 FROM circular_commits c
         LEFT JOIN circular_commit_prefixes p ON p.namespace=c.namespace AND p.sequence=c.sequence
         WHERE c.namespace=?1 AND c.sequence<?2 ORDER BY c.sequence DESC LIMIT 1",
        )?
        .query_row(params![namespace, sequence], |row| row.get(0))
        .optional()?;
    Ok(previous.unwrap_or_default())
}

pub(super) fn insert_prefix(
    connection: &Connection,
    namespace: &[u8],
    sequence: u64,
    checksum: &[u8; 32],
) -> Result<(), SqliteJournalError> {
    let previous = previous_chain(connection, namespace, sequence)?;
    let chain = chain_digest(&previous, sequence, checksum);
    connection.prepare_cached(
        "INSERT INTO circular_commit_prefixes(namespace, sequence, chain_sha256) VALUES (?1, ?2, ?3)",
    )?.execute(params![namespace, sequence, chain.as_slice()])?;
    Ok(())
}

/// Physical addresses and their namespace-local names, with their query indexes.
pub(super) const SCHEMA: &str = "
CREATE TABLE circular_frames (
    namespace BLOB NOT NULL,
    segment_sequence INTEGER NOT NULL,
    segment_operation INTEGER NOT NULL,
    sequence INTEGER NOT NULL,
    operation INTEGER NOT NULL,
    keyframe INTEGER NOT NULL,
    defines INTEGER NOT NULL,
    PRIMARY KEY(namespace, segment_sequence, segment_operation, sequence, operation)
) WITHOUT ROWID;
CREATE INDEX circular_frames_keyframe ON circular_frames(namespace, segment_sequence, segment_operation, sequence, operation) WHERE keyframe = 1;
CREATE TABLE circular_selection_subjects (
    namespace BLOB NOT NULL,
    id INTEGER NOT NULL,
    subject BLOB NOT NULL,
    PRIMARY KEY(namespace, id),
    UNIQUE(namespace, subject)
) WITHOUT ROWID;
CREATE TABLE circular_selection (
    namespace BLOB NOT NULL,
    ordinal INTEGER NOT NULL,
    sequence INTEGER NOT NULL,
    operation INTEGER NOT NULL,
    kind INTEGER NOT NULL,
    subject INTEGER NOT NULL,
    PRIMARY KEY(namespace, ordinal)
) WITHOUT ROWID;
CREATE INDEX circular_selection_kind ON circular_selection(namespace, kind, subject, ordinal);
CREATE TABLE circular_approval_effects (
    namespace BLOB NOT NULL,
    id INTEGER NOT NULL,
    effect BLOB NOT NULL,
    PRIMARY KEY(namespace, id),
    UNIQUE(namespace, effect)
) WITHOUT ROWID;
CREATE TABLE circular_approvals (
    namespace BLOB NOT NULL,
    sequence INTEGER NOT NULL,
    operation INTEGER NOT NULL,
    tag INTEGER NOT NULL,
    effect INTEGER NOT NULL,
    PRIMARY KEY(namespace, sequence, operation)
) WITHOUT ROWID;
CREATE INDEX circular_approvals_effect ON circular_approvals(namespace, effect, tag, sequence, operation);
CREATE TABLE circular_record_keys (
    namespace BLOB NOT NULL,
    key_class INTEGER NOT NULL,
    key_bytes BLOB NOT NULL,
    sequence INTEGER NOT NULL,
    operation INTEGER NOT NULL,
    ordinal INTEGER NOT NULL,
    digest BLOB NOT NULL,
    PRIMARY KEY(namespace, key_class, key_bytes)
) WITHOUT ROWID;
CREATE TABLE circular_ordinals (
    namespace BLOB NOT NULL,
    ordinal INTEGER NOT NULL,
    sequence INTEGER NOT NULL,
    operation INTEGER NOT NULL,
    record_class INTEGER NOT NULL,
    actor BLOB NOT NULL,
    port BLOB NOT NULL,
    aux_ordinal INTEGER NOT NULL,
    revision INTEGER NOT NULL,
    PRIMARY KEY(namespace, ordinal)
) WITHOUT ROWID;
CREATE INDEX circular_ordinals_class ON circular_ordinals(namespace, record_class, actor, aux_ordinal, ordinal);
CREATE INDEX circular_ordinals_port ON circular_ordinals(namespace, record_class, actor, port, aux_ordinal, ordinal);
";

#[allow(dead_code)]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct NamespaceMetadata {
    pub head: u64,
    pub commits: u64,
    pub payload_bytes: u64,
}
impl SqliteJournal {
    /// Check the saved cut and the current head in the caller's read transaction.
    pub fn matches_checkpoint_chain(
        &self,
        cut: u64,
        expected: [u8; 32],
    ) -> Result<bool, SqliteJournalError> {
        let Some(meta) = self.indexed_metadata()? else {
            return Ok(false);
        };
        Ok(cut <= meta.head
            && self.verified_chain_checksum_at(cut)? == Some(expected)
            && (cut == meta.head || self.verified_chain_checksum_at(meta.head)?.is_some())
            && self.next_namespace_commit(meta.head)?.is_none())
    }

    pub(crate) fn indexed_metadata(&self) -> Result<Option<NamespaceMetadata>, SqliteJournalError> {
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let data = self.connection.query_row(
            "SELECT last_sequence, commits, indexed_commits, payload_bytes FROM circular_namespaces WHERE namespace = ?1",
            [&namespace], |row| Ok((row.get::<_, u64>(0)?, row.get::<_, u64>(1)?, row.get::<_, u64>(2)?, row.get::<_, u64>(3)?)),
        ).optional()?;
        let Some((head, commits, indexed, payload_bytes)) = data else {
            self.validate_absent_namespace(&namespace)?;
            return Ok(None);
        };
        if commits != indexed {
            return Err(SqliteJournalError::Integrity {
                detail: "namespace has commits without column frame addresses".into(),
            });
        }
        Ok(Some(NamespaceMetadata {
            head,
            commits,
            payload_bytes,
        }))
    }
}

/// Physical framing only; these addresses never admit or number logical records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ColumnFrameAddress {
    pub position: (u64, u32),
    pub segment: (u64, u32),
    pub keyframe: bool,
    /// The frame's definitions field is not empty: it defines a name.
    pub defines: bool,
}

/// Which indexed frames of one segment a restore visits, from the preceding keyframe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SegmentFrames {
    /// Every frame: the whole segment state.
    All,
    /// The keyframe and the frames that define a name: the segment's names.
    Names,
}
impl SegmentFrames {
    fn range(self) -> &'static str {
        match self {
            Self::All => {
                "SELECT sequence, operation, keyframe, defines FROM circular_frames WHERE namespace = ?1 AND segment_sequence = ?2 AND segment_operation = ?3 AND (sequence, operation) >= (?4, ?5) AND (sequence, operation) < (?6, ?7) ORDER BY sequence, operation"
            }
            Self::Names => {
                "SELECT sequence, operation, keyframe, defines FROM circular_frames WHERE namespace = ?1 AND segment_sequence = ?2 AND segment_operation = ?3 AND (sequence, operation) >= (?4, ?5) AND (sequence, operation) < (?6, ?7) AND (keyframe = 1 OR defines = 1) ORDER BY sequence, operation"
            }
        }
    }
}

pub const KEY_CLASS_TX_RECORD: i64 = 1;
pub const KEY_CLASS_TX_OBSERVATION: i64 = 2;
pub const KEY_CLASS_SURFACE: i64 = 3;

const ORDINAL_CLASS_OTHER: i64 = 0;
const ORDINAL_CLASS_STRUCTURE: i64 = 1;
const ORDINAL_CLASS_ARRIVAL: i64 = 2;
const ORDINAL_CLASS_EMISSION: i64 = 3;
const ORDINAL_CLASS_DISPLAY: i64 = 4;
const ORDINAL_CLASS_LIFECYCLE: i64 = 5;

/// Injective canonical key bytes for `ClassKey<ProductStore>` in `circular_record_keys`.
pub fn surface_key_bytes(
    key: &crate::ClassKey<crate::ProductStore>,
) -> Result<Vec<u8>, crate::RecordCodecError> {
    let (class, tag) = key.arm();
    let class_byte = match class {
        crate::Class::Boundary => crate::CLASS_BOUNDARY,
        crate::Class::Structure => crate::record_codec::CLASS_STRUCTURE,
        crate::Class::Display => crate::record_codec::CLASS_DISPLAY,
        crate::Class::Observation => crate::CLASS_OBSERVATION,
    };
    let mut bytes = vec![class_byte, tag];
    match key {
        crate::ClassKey::Boundary(crate::BoundaryKey::EmissionBody { producer, sequence }) => {
            let encoded = crate::ProductRecordCodec.producer(producer)?;
            let len = u32::try_from(encoded.len())
                .map_err(|_| crate::RecordCodecError::LengthOutOfRange)?;
            bytes.extend_from_slice(&len.to_be_bytes());
            bytes.extend_from_slice(&encoded);
            bytes.extend_from_slice(&sequence.get().to_be_bytes());
        }
        crate::ClassKey::Display { at, .. } => {
            crate::push_stamp(&mut bytes, at)?;
            bytes.extend_from_slice(&crate::ProductRecordCodec.class_key_body(key)?);
        }
        crate::ClassKey::Observation(obs) => {
            let (crate::ObservationKey::StreamItem(at, bucket, _)
            | crate::ObservationKey::GlobalItem(at, bucket, _)) = obs;
            crate::push_stamp(&mut bytes, at)?;
            bytes.extend_from_slice(&bucket.millis().to_be_bytes());
            bytes.extend_from_slice(&crate::ProductRecordCodec.class_key_body(key)?);
        }
        _ => {
            bytes.extend_from_slice(&crate::ProductRecordCodec.class_key_body(key)?);
        }
    }
    Ok(bytes)
}

#[derive(Clone, Debug)]
pub struct PendingRecordKey {
    pub transaction: usize,
    pub operation: u32,
    pub ordinal: u64,
    pub key_class: i64,
    pub key_bytes: Vec<u8>,
    pub digest: Vec<u8>,
}

impl PendingRecordKey {
    #[must_use]
    pub fn tx_record(
        transaction: usize,
        operation: u32,
        key_bytes: [u8; 8],
        digest: [u8; 32],
    ) -> Self {
        Self {
            transaction,
            operation,
            ordinal: 0,
            key_class: KEY_CLASS_TX_RECORD,
            key_bytes: key_bytes.to_vec(),
            digest: digest.to_vec(),
        }
    }

    #[must_use]
    pub fn tx_observation(
        transaction: usize,
        operation: u32,
        key_bytes: [u8; 8],
        digest: [u8; 32],
        owner_bytes: &[u8],
    ) -> Self {
        let mut blob = Vec::with_capacity(digest.len() + owner_bytes.len());
        blob.extend_from_slice(&digest);
        blob.extend_from_slice(owner_bytes);
        Self {
            transaction,
            operation,
            ordinal: 0,
            key_class: KEY_CLASS_TX_OBSERVATION,
            key_bytes: key_bytes.to_vec(),
            digest: blob,
        }
    }

    pub fn surface(
        transaction: usize,
        operation: u32,
        ordinal: u64,
        record: &crate::Record<crate::ProductStore>,
    ) -> Result<Self, crate::RecordCodecError> {
        Ok(Self {
            transaction,
            operation,
            ordinal,
            key_class: KEY_CLASS_SURFACE,
            key_bytes: surface_key_bytes(record.header().key())?,
            digest: Vec::new(),
        })
    }
}

#[derive(Clone, Debug)]
pub struct PendingOrdinal {
    pub transaction: usize,
    pub operation: u32,
    /// Zero-based surface position in `[0..end)`.
    pub ordinal: u64,
    pub record_class: i64,
    pub actor: Vec<u8>,
    pub port: Vec<u8>,
    pub aux_ordinal: u64,
    pub revision: u64,
}

impl PendingOrdinal {
    pub fn of(
        transaction: usize,
        operation: u32,
        ordinal: u64,
        record: &crate::Record<crate::ProductStore>,
    ) -> Result<Self, crate::RecordCodecError> {
        use crate::surface_index::BoundaryCoordinate;
        let revision = record.header().at().revision().get();
        let (record_class, actor, port, aux_ordinal) = match record {
            crate::Record::Structure(_) => {
                (ORDINAL_CLASS_STRUCTURE, Vec::new(), Vec::new(), ordinal)
            }
            crate::Record::Boundary(row) => match row.coordinate() {
                Some(BoundaryCoordinate::Arrival(actor, port, index)) => (
                    ORDINAL_CLASS_ARRIVAL,
                    crate::ProductRecordCodec.producer(actor)?,
                    port.map_or_else(Vec::new, |p| p.as_str().as_bytes().to_vec()),
                    index,
                ),
                Some(BoundaryCoordinate::Emission(producer, port, cause)) => (
                    ORDINAL_CLASS_EMISSION,
                    crate::ProductRecordCodec.producer(producer)?,
                    port.as_str().as_bytes().to_vec(),
                    cause,
                ),
                None => (ORDINAL_CLASS_OTHER, Vec::new(), Vec::new(), 0),
            },
            crate::Record::Display(row) => {
                let crate::ClassKey::Display { key, .. } = row.header().key() else {
                    unreachable!("display key")
                };
                (
                    ORDINAL_CLASS_DISPLAY,
                    crate::ProductRecordCodec.producer(row.header().at().producer())?,
                    crate::display_key_bytes(key)?,
                    row.header().at().sequence().get(),
                )
            }
            crate::Record::Observation(row)
                if matches!(
                    row.fact(),
                    crate::ObservationFact::Lifecycle(_) | crate::ObservationFact::Restart(_)
                ) =>
            {
                if let crate::ClassKey::Observation(crate::ObservationKey::StreamItem(_, _, item)) =
                    row.header().key()
                {
                    (
                        ORDINAL_CLASS_LIFECYCLE,
                        vec![item.kind().tag()],
                        Vec::new(),
                        ordinal,
                    )
                } else {
                    (ORDINAL_CLASS_OTHER, Vec::new(), Vec::new(), 0)
                }
            }
            _ => (ORDINAL_CLASS_OTHER, Vec::new(), Vec::new(), 0),
        };
        Ok(Self {
            transaction,
            operation,
            ordinal,
            record_class,
            actor,
            port,
            aux_ordinal,
            revision,
        })
    }
}

/// An admitted record's address before its transaction receives a commit sequence.
/// Subject bytes are opaque to storage; `None` uses the unnamed subject number zero.
#[derive(Clone, Debug)]
pub struct PendingSelection {
    pub transaction: usize,
    pub operation: u32,
    pub ordinal: u64,
    pub kind: u8,
    pub subject: Option<Vec<u8>>,
}

/// Physical index updates for the admitted group, committed alongside its journal rows.
#[derive(Default)]
pub struct PendingAddresses {
    pub selections: Vec<PendingSelection>,
    pub port_heads: Vec<PendingPortHead>,
    pub approvals: Vec<PendingApproval>,
    pub record_keys: Vec<PendingRecordKey>,
    pub ordinals: Vec<PendingOrdinal>,
}

impl PendingAddresses {
    /// A surface row is assigned its zero-based position at admission. Port and
    /// selection queries expose the corresponding one-based publication ordinal.
    pub fn index_published_record(
        &mut self,
        transaction: usize,
        operation: u32,
        position: u64,
        record: &crate::Record<crate::ProductStore>,
        port: Option<PortKey>,
        selection: Option<(u8, Option<Vec<u8>>)>,
    ) -> Result<(), crate::RecordCodecError> {
        self.record_keys.push(PendingRecordKey::surface(
            transaction,
            operation,
            position,
            record,
        )?);
        self.ordinals.push(PendingOrdinal::of(
            transaction,
            operation,
            position,
            record,
        )?);
        let ordinal = position + 1;
        if let Some(key) = port {
            self.port_heads.push(PendingPortHead {
                transaction,
                operation,
                ordinal,
                key,
            });
        }
        if let Some((kind, subject)) = selection {
            self.selections.push(PendingSelection {
                transaction,
                operation,
                ordinal,
                kind,
                subject,
            });
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
pub enum PortSide {
    Inlet,
    Outlet,
}

impl PortSide {
    fn sql(self) -> i64 {
        match self {
            Self::Inlet => 0,
            Self::Outlet => 1,
        }
    }
}

#[derive(Clone, Debug)]
pub struct PortKey {
    actor: Vec<u8>,
    side: PortSide,
    port: circular_core::PortId,
}

impl PortKey {
    pub fn new(
        actor: &circular_runtime::ActorId,
        side: PortSide,
        port: &circular_core::PortId,
    ) -> Result<Self, crate::RecordCodecError> {
        Ok(Self {
            actor: crate::ProductRecordCodec.producer(actor)?,
            side,
            port: port.clone(),
        })
    }

    pub fn of(
        record: &crate::Record<crate::ProductStore>,
    ) -> Result<Option<Self>, crate::RecordCodecError> {
        use crate::surface_index::BoundaryCoordinate;
        let crate::Record::Boundary(row) = record else {
            return Ok(None);
        };
        let (actor, side, port) = match row.coordinate() {
            Some(BoundaryCoordinate::Arrival(actor, Some(port), _)) => {
                (actor, PortSide::Inlet, port)
            }
            Some(BoundaryCoordinate::Emission(actor, port, _)) => (actor, PortSide::Outlet, port),
            _ => return Ok(None),
        };
        Self::new(actor, side, port).map(Some)
    }
}

pub struct PendingPortHead {
    pub transaction: usize,
    pub operation: u32,
    pub ordinal: u64,
    pub key: PortKey,
}

const UPSERT_HEAD: &str =
    "INSERT INTO circular_port_heads(namespace, actor, side, port, sequence, operation, ordinal)
    VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
    ON CONFLICT(namespace, actor, side, port) DO UPDATE SET
    sequence = excluded.sequence, operation = excluded.operation, ordinal = excluded.ordinal
    WHERE excluded.ordinal > circular_port_heads.ordinal";

fn write_head(
    statement: &mut rusqlite::Statement<'_>,
    namespace: &[u8],
    key: &PortKey,
    sequence: u64,
    operation: u32,
    ordinal: u64,
) -> Result<(), SqliteJournalError> {
    statement.execute(params![
        namespace,
        key.actor,
        key.side.sql(),
        key.port.as_str(),
        sequence,
        operation,
        ordinal
    ])?;
    Ok(())
}

pub(super) fn insert_port_heads(
    connection: &Connection,
    namespace: Option<&str>,
    sequence: u64,
    heads: &[&PendingPortHead],
) -> Result<(), SqliteJournalError> {
    if heads.is_empty() {
        return Ok(());
    }
    let namespace = namespace.map(namespace_envelope_prefix).unwrap_or_default();
    let mut insert = connection.prepare_cached(UPSERT_HEAD)?;
    for head in heads {
        write_head(
            &mut insert,
            &namespace,
            &head.key,
            sequence,
            head.operation,
            head.ordinal,
        )?;
    }
    Ok(())
}

impl SqliteJournal {
    /// Physical commit, operation and one-based publication ordinal of this port.
    pub fn port_head(&self, key: &PortKey) -> Result<Option<(u64, u32, u64)>, SqliteJournalError> {
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let mut statement = self.connection.prepare_cached(
            "SELECT sequence, operation, ordinal FROM circular_port_heads
             WHERE namespace = ?1 AND actor = ?2 AND side = ?3 AND port = ?4",
        )?;
        Ok(statement
            .query_row(
                params![namespace, key.actor, key.side.sql(), key.port.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?)
    }

    /// Reconstruct the namespace indexes from a full replay's admitted rows.
    pub fn restore_product_indexes(
        &self,
        fold: &crate::ProductJournalFold,
        selection: impl Fn(
            &crate::Record<crate::ProductStore>,
        ) -> Result<Option<(u8, Option<Vec<u8>>)>, String>,
        outcome: impl Fn(&crate::Record<crate::ProductStore>) -> Result<Option<Vec<u8>>, String>,
    ) -> Result<(), SqliteJournalError> {
        let published = fold.published();
        if fold.restored_from_checkpoint() {
            return Ok(());
        }
        let namespace = self
            .namespace()
            .ok_or("product indexes require a namespace".to_owned())?;
        let prefix = namespace_envelope_prefix(namespace);
        let transaction = self.connection.unchecked_transaction()?;
        let replayed_head = fold.last_namespace_sequence();
        let actual_head: Option<u64> = transaction.query_row(
            "SELECT MAX(sequence) FROM circular_commits WHERE namespace = ?1",
            [&prefix],
            |row| row.get(0),
        )?;
        if actual_head.unwrap_or(0) != replayed_head {
            return Err("namespace head differs from the replayed prefix"
                .to_owned()
                .into());
        }
        let stored: Option<(u64, bool)> = transaction
            .query_row(
                "SELECT last_sequence, indexed_commits = commits AND prefix_invalidated = 0
                 FROM circular_namespaces WHERE namespace = ?1",
                [&prefix],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if replayed_head == 0 {
            if stored.is_some() {
                for table in [
                    "circular_commit_prefixes",
                    "circular_frames",
                    "circular_selection",
                    "circular_selection_subjects",
                    "circular_approvals",
                    "circular_approval_effects",
                    "circular_record_keys",
                    "circular_ordinals",
                    "circular_port_heads",
                    "circular_namespaces",
                ] {
                    transaction.execute(
                        &format!("DELETE FROM {table} WHERE namespace=?1"),
                        [&prefix],
                    )?;
                }
                transaction.commit()?;
            }
            return Ok(());
        }
        if stored == Some((replayed_head, true)) {
            let (ordinals, surface, tx_keys, heads, complete_addresses): (usize, usize, usize, usize, bool) = transaction.query_row(
                "SELECT (SELECT count(*) FROM circular_ordinals WHERE namespace=?1),
                        (SELECT count(*) FROM circular_record_keys WHERE namespace=?1 AND key_class=?2),
                        (SELECT count(*) FROM circular_record_keys WHERE namespace=?1 AND key_class IN (?3,?4)),
                        (SELECT count(*) FROM circular_port_heads WHERE namespace=?1),
                        commits = (SELECT count(*) FROM circular_commit_prefixes WHERE namespace=?1)
                 FROM circular_namespaces WHERE namespace=?1",
                params![prefix, KEY_CLASS_SURFACE, KEY_CLASS_TX_RECORD, KEY_CLASS_TX_OBSERVATION],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
            )?;
            if ordinals == published.records().len()
                && surface == ordinals
                && Some(tx_keys) == fold.transaction_key_count()
                && heads == published.port_count()
                && complete_addresses
                && self.approval_counts_match(&prefix)?
            {
                return Ok(());
            }
        }
        for table in [
            "circular_commit_prefixes",
            "circular_frames",
            "circular_selection",
            "circular_selection_subjects",
            "circular_approvals",
            "circular_approval_effects",
            "circular_record_keys",
            "circular_ordinals",
            "circular_port_heads",
        ] {
            transaction.execute(
                &format!("DELETE FROM {table} WHERE namespace=?1"),
                [&prefix],
            )?;
        }
        transaction.execute(
            "INSERT INTO circular_namespaces(
                 namespace, commits, indexed_commits, prefix_invalidated,
                 last_sequence, payload_bytes, approval_rows, approval_effects
             ) VALUES (?1, 0, 0, 1, ?2, 0, 0, 0)
             ON CONFLICT(namespace) DO UPDATE SET
                 indexed_commits = 0, approval_rows = 0, approval_effects = 0",
            params![prefix, replayed_head],
        )?;
        let mut reader = crate::ProductJournalReader::default();
        let mut next_ordinal = 0;
        let mut commits = 0_u64;
        let mut payload_bytes = 0_u64;
        self.visit_namespace(0, replayed_head, |sequence, bytes| {
            commits += 1;
            payload_bytes += bytes.len() as u64;
            let sequence = sequence.get();
            let checksum = transaction
                .prepare_cached("SELECT payload_sha256 FROM circular_commits WHERE sequence=?1")?
                .query_row([sequence], |row| row.get(0))?;
            insert_prefix(&transaction, &prefix, sequence, &checksum)?;
            let tx = reader.read_payload(sequence, bytes)?;
            let (frames, approvals) = crate::column_codec::frame_addresses(sequence, bytes)?;
            insert_frames(&transaction, Some(namespace), &frames)?;
            let mut addresses = PendingAddresses::default();
            index_transaction(&crate::ProductJournalCodec, &mut addresses, 0, &tx, true)
                .map_err(|error| crate::ProductJournalCodec.decode_error_at(sequence, error))?;
            let rows = crate::ArrivalProjection::new()
                .project_positions(&tx)
                .map_err(|error| {
                    crate::ProductJournalCodec.projection_error_at(sequence, &tx, error)
                })?;
            for (operation, row) in rows {
                let position = published
                    .position_of_key(row.record().header().key())
                    .ok_or("index row absent from replayed publication".to_owned())?;
                let records = published.records();
                let record = records.row(position);
                if let Some(effect) = outcome(&record)? {
                    addresses.approvals.push(PendingApproval::Outcome {
                        transaction: 0,
                        operation,
                        effect,
                    });
                }
                if position != next_ordinal {
                    if position > next_ordinal {
                        return Err("index row out of replay order".to_owned().into());
                    }
                    continue;
                }
                let ordinal = next_ordinal as u64;
                next_ordinal += 1;
                let codec_error = |e: crate::RecordCodecError| SqliteJournalError::Integrity {
                    detail: e.to_string(),
                };
                addresses
                    .index_published_record(
                        0,
                        operation,
                        ordinal,
                        &record,
                        PortKey::of(&record).map_err(codec_error)?,
                        selection(&record)?,
                    )
                    .map_err(codec_error)?;
            }
            insert_port_heads(
                &transaction,
                Some(namespace),
                sequence,
                &addresses.port_heads.iter().collect::<Vec<_>>(),
            )?;
            insert_selections(
                &transaction,
                Some(namespace),
                sequence,
                &addresses.selections.iter().collect::<Vec<_>>(),
            )?;
            insert_record_keys(
                &transaction,
                Some(namespace),
                sequence,
                &addresses.record_keys.iter().collect::<Vec<_>>(),
            )?;
            insert_ordinals(
                &transaction,
                Some(namespace),
                sequence,
                &addresses.ordinals.iter().collect::<Vec<_>>(),
            )?;
            insert_approvals(
                &transaction,
                Some(namespace),
                sequence,
                &approvals,
                &addresses.approvals.iter().collect::<Vec<_>>(),
            )?;
            Ok::<_, SqliteJournalError>(())
        })??;
        if next_ordinal != published.records().len() {
            return Err("incomplete replayed ordinal index".to_owned().into());
        }
        let updated = transaction.execute(
            "UPDATE circular_namespaces
             SET commits = ?2, last_sequence = ?3, payload_bytes = ?4,
                 indexed_commits = ?2, prefix_invalidated = 0
             WHERE namespace = ?1
               AND ?2 = (SELECT count(*) FROM circular_commit_prefixes WHERE namespace = ?1)",
            params![prefix, commits, replayed_head, payload_bytes],
        )?;
        if updated != 1 {
            return Err("replayed commits disagree with namespace metadata"
                .to_owned()
                .into());
        }
        transaction.commit()?;
        Ok(())
    }
}

/// Indexed effects named by approval openings and admitted outcome records.
pub enum PendingApproval {
    /// The target effect an approval opening in this transaction names.
    Target { transaction: usize, effect: Vec<u8> },
    /// This append operation is one effect's own outcome arrival.
    Outcome {
        transaction: usize,
        operation: u32,
        effect: Vec<u8>,
    },
}

/// One approval operation (open, approve, settle) inside a commit, with its inline key.
#[derive(Debug)]
pub struct ApprovalOperationAddress {
    pub sequence: u64,
    pub operation: u32,
    pub tag: u8,
    pub key: Vec<u8>,
}

/// An approval index row: an approval operation, or a named effect's outcome append.
#[derive(Debug)]
pub enum ApprovalAddress {
    Operation(ApprovalOperationAddress),
    Outcome {
        sequence: u64,
        operation: u32,
        effect: Vec<u8>,
    },
}

impl ApprovalAddress {
    pub fn sequence(&self) -> u64 {
        match self {
            Self::Operation(address) => address.sequence,
            Self::Outcome { sequence, .. } => *sequence,
        }
    }
}

/// A selected address and its original subject spelling, without a body copy.
#[derive(Debug)]
pub struct SelectionAddress {
    pub ordinal: u64,
    pub sequence: u64,
    pub operation: u32,
    pub kind: u8,
    pub subject: Option<Vec<u8>>,
}

enum NameTable {
    SelectionSubject,
    ApprovalEffect,
}

fn name_number(
    connection: &Connection,
    table: NameTable,
    namespace: &[u8],
    subject: &[u8],
) -> Result<u64, SqliteJournalError> {
    let (lookup, next, insert) = match table {
        NameTable::SelectionSubject => (
            "SELECT id FROM circular_selection_subjects WHERE namespace = ?1 AND subject = ?2",
            "SELECT COALESCE(MAX(id), 0) + 1 FROM circular_selection_subjects WHERE namespace = ?1",
            "INSERT INTO circular_selection_subjects(namespace, id, subject) VALUES (?1, ?2, ?3)",
        ),
        NameTable::ApprovalEffect => (
            "SELECT id FROM circular_approval_effects WHERE namespace = ?1 AND effect = ?2",
            "SELECT COALESCE(MAX(id), 0) + 1 FROM circular_approval_effects WHERE namespace = ?1",
            "INSERT INTO circular_approval_effects(namespace, id, effect) VALUES (?1, ?2, ?3)",
        ),
    };
    if let Some(id) = connection
        .query_row(lookup, params![namespace, subject], |row| row.get(0))
        .optional()?
    {
        return Ok(id);
    }
    let id: u64 = connection.query_row(next, [namespace], |row| row.get(0))?;
    connection.execute(insert, params![namespace, id, subject])?;
    Ok(id)
}

pub(super) fn insert_selections(
    connection: &Connection,
    namespace: Option<&str>,
    sequence: u64,
    selections: &[&PendingSelection],
) -> Result<(), SqliteJournalError> {
    if selections.is_empty() {
        return Ok(());
    }
    let namespace = namespace.map(namespace_envelope_prefix).unwrap_or_default();
    let mut insert = connection.prepare_cached(
        "INSERT INTO circular_selection(namespace, ordinal, sequence, operation, kind, subject) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?;
    for selection in selections {
        let subject = selection
            .subject
            .as_deref()
            .map(|subject| {
                name_number(connection, NameTable::SelectionSubject, &namespace, subject)
            })
            .transpose()?
            .unwrap_or(0);
        insert.execute(params![
            namespace,
            selection.ordinal,
            sequence,
            selection.operation,
            selection.kind,
            subject
        ])?;
    }
    Ok(())
}

pub(super) fn insert_approvals(
    connection: &Connection,
    namespace: Option<&str>,
    sequence: u64,
    operations: &[ApprovalOperationAddress],
    pending: &[&PendingApproval],
) -> Result<Vec<u32>, SqliteJournalError> {
    if operations.is_empty() && pending.is_empty() {
        return Ok(Vec::new());
    }
    let namespace = namespace.map(namespace_envelope_prefix).unwrap_or_default();
    let mut insert = connection.prepare_cached(
        "INSERT INTO circular_approvals(namespace, sequence, operation, tag, effect) VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    let mut largest_effect = 0;
    for address in operations {
        let effect = name_number(
            connection,
            NameTable::ApprovalEffect,
            &namespace,
            &address.key,
        )?;
        largest_effect = largest_effect.max(effect);
        insert.execute(params![
            namespace,
            sequence,
            address.operation,
            address.tag,
            effect
        ])?;
    }
    for item in pending {
        if let PendingApproval::Target { effect, .. } = item {
            largest_effect = largest_effect.max(name_number(
                connection,
                NameTable::ApprovalEffect,
                &namespace,
                effect,
            )?);
        }
    }
    let mut outcome = connection.prepare_cached(
        "INSERT INTO circular_approvals(namespace, sequence, operation, tag, effect) \
         SELECT ?1, ?2, ?3, ?4, id FROM circular_approval_effects WHERE namespace = ?1 AND effect = ?5",
    )?;
    let mut inserted = Vec::new();
    for item in pending {
        if let PendingApproval::Outcome {
            operation, effect, ..
        } = item
            && outcome.execute(params![namespace, sequence, operation, APPEND, effect])? != 0
        {
            inserted.push(*operation);
        }
    }
    connection
        .prepare_cached(
            "UPDATE circular_namespaces SET approval_rows = approval_rows + ?2,
         approval_effects = max(approval_effects, ?3) WHERE namespace=?1",
        )?
        .execute(params![
            namespace,
            operations.len() + inserted.len(),
            largest_effect
        ])?;
    Ok(inserted)
}

impl SqliteJournal {
    /// Every approval row of this namespace in commit order. A namespace with unframed
    /// commits is refused (its rows may be missing); an absent namespace has none.
    pub fn approval_addresses(&self) -> Result<Vec<ApprovalAddress>, SqliteJournalError> {
        if self.indexed_metadata()?.is_none() {
            return Ok(Vec::new());
        }
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let mut statement = self.connection.prepare(
            "SELECT a.sequence, a.operation, a.tag, n.effect \
             FROM circular_approvals a LEFT JOIN circular_approval_effects n \
             ON n.namespace = a.namespace AND n.id = a.effect \
             WHERE a.namespace = ?1 ORDER BY a.sequence, a.operation",
        )?;
        let mut rows = statement.query([namespace])?;
        let mut addresses = Vec::new();
        while let Some(row) = rows.next()? {
            let address = approval_address(row)?;
            addresses.push(match address.tag {
                APPEND => ApprovalAddress::Outcome {
                    sequence: address.sequence,
                    operation: address.operation,
                    effect: address.key,
                },
                _ => ApprovalAddress::Operation(address),
            });
        }
        Ok(addresses)
    }

    /// Openings in the published commit interval, under the same namespace refusal.
    pub fn approval_openings(
        &self,
        after: u64,
        through: u64,
    ) -> Result<Vec<ApprovalOperationAddress>, SqliteJournalError> {
        if self.indexed_metadata()?.is_none() {
            return Ok(Vec::new());
        }
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let mut statement = self.connection.prepare(
            "SELECT a.sequence, a.operation, a.tag, n.effect \
             FROM circular_approvals a LEFT JOIN circular_approval_effects n \
             ON n.namespace = a.namespace AND n.id = a.effect \
             WHERE a.namespace = ?1 AND a.tag = ?2 AND a.sequence > ?3 \
             AND a.sequence <= ?4 ORDER BY a.sequence, a.operation",
        )?;
        let mut rows = statement.query(params![namespace, OPEN_APPROVAL, after, through])?;
        let mut addresses = Vec::new();
        while let Some(row) = rows.next()? {
            addresses.push(approval_address(row)?);
        }
        Ok(addresses)
    }

    /// The first opening of this approval key in commit order, under the same refusal.
    pub fn approval_opening(
        &self,
        key: &[u8],
    ) -> Result<Option<ApprovalOperationAddress>, SqliteJournalError> {
        if self.indexed_metadata()?.is_none() {
            return Ok(None);
        }
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let mut statement = self.connection.prepare(
            "SELECT a.sequence, a.operation, a.tag, n.effect \
             FROM circular_approvals a LEFT JOIN circular_approval_effects n \
             ON n.namespace = a.namespace AND n.id = a.effect \
             WHERE a.namespace = ?1 AND a.effect = \
             (SELECT id FROM circular_approval_effects WHERE namespace = ?1 AND effect = ?2) \
             AND a.tag = ?3 ORDER BY a.sequence, a.operation LIMIT 1",
        )?;
        let mut rows = statement.query(params![namespace, key, OPEN_APPROVAL])?;
        rows.next()?.map(approval_address).transpose()
    }
}

fn approval_address(
    row: &rusqlite::Row<'_>,
) -> Result<ApprovalOperationAddress, SqliteJournalError> {
    let tag = u8::try_from(row.get::<_, i64>(2)?)
        .ok()
        .filter(|tag| {
            matches!(
                *tag,
                APPEND | OPEN_APPROVAL | APPROVE_APPROVAL | SETTLE_APPROVAL
            )
        })
        .ok_or_else(|| SqliteJournalError::Integrity {
            detail: "unknown approval address tag".into(),
        })?;
    let key = row
        .get::<_, Option<Vec<u8>>>(3)?
        .ok_or_else(|| SqliteJournalError::Integrity {
            detail: "approval address has no effect name".into(),
        })?;
    Ok(ApprovalOperationAddress {
        sequence: row.get(0)?,
        operation: row.get(1)?,
        tag,
        key,
    })
}

impl SqliteJournal {
    /// Read addresses and their original commits in one SQLite read transaction.
    pub fn read_transaction<T, E>(
        &self,
        read: impl FnOnce(&Self) -> Result<T, E>,
    ) -> Result<Result<T, E>, SqliteJournalError> {
        let transaction = self.connection.unchecked_transaction()?;
        let result = read(self);
        transaction.commit()?;
        Ok(result)
    }

    /// The whole file's physical head, including other namespaces.
    pub fn last_commit_sequence(&self) -> Result<u64, SqliteJournalError> {
        let sequence = self.connection.query_row(
            "SELECT last_sequence FROM circular_meta WHERE singleton = 1",
            [],
            |row| row.get(0),
        )?;
        sqlite_sequence(sequence)
    }

    pub fn selection_subjects(&self) -> Result<Vec<(u64, Vec<u8>)>, SqliteJournalError> {
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let mut statement = self.connection.prepare(
            "SELECT id, subject FROM circular_selection_subjects WHERE namespace = ?1 ORDER BY id",
        )?;
        Ok(statement
            .query_map([namespace], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?)
    }

    /// One indexed backward step for one kind and subject, bounded by publication ordinal.
    pub fn latest_selection(
        &self,
        kind: u8,
        subject: u64,
        through: u64,
    ) -> Result<Option<SelectionAddress>, SqliteJournalError> {
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let mut statement = self.connection.prepare_cached(
            "SELECT s.ordinal, s.sequence, s.operation, s.kind, n.subject \
             FROM circular_selection s LEFT JOIN circular_selection_subjects n \
             ON n.namespace = s.namespace AND n.id = s.subject \
             WHERE s.namespace = ?1 AND s.kind = ?2 AND s.subject = ?3 AND s.ordinal <= ?4 \
             ORDER BY s.ordinal DESC LIMIT 1",
        )?;
        Ok(statement
            .query_row(
                params![namespace, kind, subject, through],
                selection_address,
            )
            .optional()?)
    }

    /// Unnamed records of one kind, bounded by both publication and physical commit.
    pub fn selections_of_kind(
        &self,
        kind: u8,
        ordinal: u64,
        sequence: u64,
    ) -> Result<Vec<SelectionAddress>, SqliteJournalError> {
        self.read_kind_selections(kind, ordinal, sequence, "AND s.subject = 0")
    }

    /// Records of one kind across all subjects, in publication order.
    pub fn selections_of_kind_all_subjects(
        &self,
        kind: u8,
        ordinal: u64,
        sequence: u64,
    ) -> Result<Vec<SelectionAddress>, SqliteJournalError> {
        self.read_kind_selections(kind, ordinal, sequence, "")
    }

    fn read_kind_selections(
        &self,
        kind: u8,
        ordinal: u64,
        sequence: u64,
        subject_filter: &str,
    ) -> Result<Vec<SelectionAddress>, SqliteJournalError> {
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let mut statement = self.connection.prepare_cached(&format!(
            "SELECT s.ordinal, s.sequence, s.operation, s.kind, n.subject \
             FROM circular_selection s INDEXED BY circular_selection_kind \
             LEFT JOIN circular_selection_subjects n ON n.namespace = s.namespace AND n.id = s.subject \
             WHERE s.namespace = ?1 AND s.kind = ?2 {subject_filter} AND s.ordinal <= ?3 AND s.sequence <= ?4 \
             ORDER BY s.ordinal"
        ))?;
        Ok(statement
            .query_map(
                params![namespace, kind, ordinal, sequence],
                selection_address,
            )?
            .collect::<Result<_, _>>()?)
    }
}

fn selection_address(row: &rusqlite::Row<'_>) -> rusqlite::Result<SelectionAddress> {
    Ok(SelectionAddress {
        ordinal: row.get(0)?,
        sequence: row.get(1)?,
        operation: row.get(2)?,
        kind: row.get(3)?,
        subject: row.get(4)?,
    })
}

pub(super) fn insert_frames(
    connection: &Connection,
    namespace: Option<&str>,
    frames: &[ColumnFrameAddress],
) -> Result<(), SqliteJournalError> {
    let namespace = namespace.map(namespace_envelope_prefix).unwrap_or_default();
    let mut insert = connection.prepare_cached(
        "INSERT INTO circular_frames(namespace, segment_sequence, segment_operation, sequence, operation, keyframe, defines) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?;
    for frame in frames {
        insert.execute(params![
            namespace,
            frame.segment.0,
            frame.segment.1,
            frame.position.0,
            frame.position.1,
            frame.keyframe,
            frame.defines
        ])?;
    }
    Ok(())
}

pub(super) fn insert_record_keys(
    connection: &Connection,
    namespace: Option<&str>,
    sequence: u64,
    keys: &[&PendingRecordKey],
) -> Result<(), SqliteJournalError> {
    if keys.is_empty() {
        return Ok(());
    }
    let namespace = namespace.map(namespace_envelope_prefix).unwrap_or_default();
    let mut insert = connection.prepare_cached(
        "INSERT OR IGNORE INTO circular_record_keys(namespace, key_class, key_bytes, sequence, operation, ordinal, digest)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?;
    for entry in keys {
        insert.execute(params![
            namespace,
            entry.key_class,
            entry.key_bytes,
            sequence,
            entry.operation,
            entry.ordinal,
            entry.digest,
        ])?;
    }
    Ok(())
}

pub(super) fn insert_ordinals(
    connection: &Connection,
    namespace: Option<&str>,
    sequence: u64,
    ordinals: &[&PendingOrdinal],
) -> Result<(), SqliteJournalError> {
    if ordinals.is_empty() {
        return Ok(());
    }
    let namespace = namespace.map(namespace_envelope_prefix).unwrap_or_default();
    let mut insert = connection.prepare_cached(
        "INSERT INTO circular_ordinals(namespace, ordinal, sequence, operation, record_class, actor, port, aux_ordinal, revision)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )?;
    for entry in ordinals {
        insert.execute(params![
            namespace,
            entry.ordinal,
            sequence,
            entry.operation,
            entry.record_class,
            entry.actor,
            entry.port,
            entry.aux_ordinal,
            entry.revision,
        ])?;
    }
    Ok(())
}

fn decode_actor_bytes(bytes: &[u8]) -> Result<circular_runtime::ActorId, SqliteJournalError> {
    let value = crate::product_identity::identity_value(bytes).map_err(|error| {
        SqliteJournalError::Integrity {
            detail: format!("indexed actor identity bytes: {error}"),
        }
    })?;
    crate::product_identity::record_actor_from_value(&value).map_err(|error| {
        SqliteJournalError::Integrity {
            detail: format!("indexed actor identity value: {error}"),
        }
    })
}

impl SqliteJournal {
    /// Visit just the preceding keyframe and the selected subsequent frames of one segment.
    /// The caller checks every selected address against the original framing.
    pub(crate) fn visit_segment_frames(
        &self,
        segment: (u64, u32),
        before: (u64, u32),
        frames: SegmentFrames,
        mut visit: impl FnMut(ColumnFrameAddress) -> Result<(), SqliteJournalError>,
    ) -> Result<(), SqliteJournalError> {
        self.indexed_metadata()?;
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let mut keyframe = self.connection.prepare_cached(
            "SELECT sequence, operation FROM circular_frames WHERE namespace = ?1 AND segment_sequence = ?2 AND segment_operation = ?3 AND keyframe = 1 AND (sequence, operation) < (?4, ?5) ORDER BY sequence DESC, operation DESC LIMIT 1",
        )?;
        let start: Option<(u64, u32)> = keyframe
            .query_row(
                params![namespace, segment.0, segment.1, before.0, before.1],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let start = start.ok_or_else(|| SqliteJournalError::Integrity {
            detail: "column segment has no preceding keyframe".into(),
        })?;
        let mut statement = self.connection.prepare_cached(frames.range())?;
        let mut rows = statement.query(params![
            namespace, segment.0, segment.1, start.0, start.1, before.0, before.1
        ])?;
        while let Some(row) = rows.next()? {
            visit(ColumnFrameAddress {
                position: (row.get(0)?, row.get(1)?),
                segment,
                keyframe: row.get(2)?,
                defines: row.get(3)?,
            })?;
        }
        drop(rows);
        Ok(())
    }

    pub(crate) fn has_segment_frame_between(
        &self,
        segment: (u64, u32),
        after: (u64, u32),
        before: (u64, u32),
    ) -> Result<bool, SqliteJournalError> {
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let mut statement = self.connection.prepare_cached(
            "SELECT EXISTS(
                SELECT 1 FROM circular_frames
                WHERE namespace = ?1 AND segment_sequence = ?2 AND segment_operation = ?3
                  AND (sequence, operation) > (?4, ?5) AND (sequence, operation) < (?6, ?7)
            )",
        )?;
        Ok(statement.query_row(
            params![
                namespace, segment.0, segment.1, after.0, after.1, before.0, before.1
            ],
            |row| row.get(0),
        )?)
    }

    pub fn tx_record_key_digest(
        &self,
        key_bytes: &[u8; 8],
    ) -> Result<Option<[u8; 32]>, SqliteJournalError> {
        self.tx_record_key_digest_before(key_bytes, u64::MAX)
    }

    pub fn tx_observation_key_entry(
        &self,
        key_bytes: &[u8; 8],
    ) -> Result<Option<([u8; 32], Vec<u8>)>, SqliteJournalError> {
        self.tx_observation_key_entry_before(key_bytes, u64::MAX)
    }

    pub fn tx_record_key_digest_before(
        &self,
        key_bytes: &[u8; 8],
        before_sequence: u64,
    ) -> Result<Option<[u8; 32]>, SqliteJournalError> {
        let Some(blob) = self.tx_key_blob(KEY_CLASS_TX_RECORD, key_bytes, before_sequence)? else {
            return Ok(None);
        };
        let digest: [u8; 32] = blob.try_into().map_err(|_| SqliteJournalError::Integrity {
            detail: "indexed transaction record key digest is not 32 bytes".into(),
        })?;
        Ok(Some(digest))
    }

    pub fn tx_observation_key_entry_before(
        &self,
        key_bytes: &[u8; 8],
        before_sequence: u64,
    ) -> Result<Option<([u8; 32], Vec<u8>)>, SqliteJournalError> {
        let Some(blob) = self.tx_key_blob(KEY_CLASS_TX_OBSERVATION, key_bytes, before_sequence)?
        else {
            return Ok(None);
        };
        let Some((digest_slice, owner_slice)) = blob.split_at_checked(32) else {
            return Err(SqliteJournalError::Integrity {
                detail: "indexed transaction observation entry is shorter than 32 bytes".into(),
            });
        };
        if owner_slice.is_empty() {
            return Err(SqliteJournalError::Integrity {
                detail: "indexed transaction observation entry has no owner".into(),
            });
        }
        let digest: [u8; 32] = digest_slice
            .try_into()
            .expect("split_at_checked guarantees 32 bytes");
        Ok(Some((digest, owner_slice.to_vec())))
    }

    fn tx_key_blob(
        &self,
        key_class: i64,
        key_bytes: &[u8],
        before_sequence: u64,
    ) -> Result<Option<Vec<u8>>, SqliteJournalError> {
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let mut statement = self.connection.prepare_cached(
            "SELECT digest FROM circular_record_keys
             WHERE namespace = ?1 AND key_class = ?2 AND key_bytes = ?3 AND sequence < ?4",
        )?;
        Ok(statement
            .query_row(
                params![
                    namespace,
                    key_class,
                    key_bytes,
                    before_sequence.min(i64::MAX as u64)
                ],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Look up `(sequence, operation, ordinal)` for an encoded `ClassKey<ProductStore>`.
    pub fn surface_key_address(
        &self,
        key_bytes: &[u8],
    ) -> Result<Option<(u64, u32, u64)>, SqliteJournalError> {
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let mut statement = self.connection.prepare_cached(
            "SELECT sequence, operation, ordinal FROM circular_record_keys
             WHERE namespace = ?1 AND key_class = ?2 AND key_bytes = ?3",
        )?;
        Ok(statement
            .query_row(params![namespace, KEY_CLASS_SURFACE, key_bytes], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .optional()?)
    }

    /// Resolve and decode the committed `Record<ProductStore>` for `key` via `circular_record_keys`.
    pub fn surface_record_for_key(
        &self,
        reader: &mut crate::ProductJournalReader,
        key: &crate::ClassKey<crate::ProductStore>,
    ) -> Result<Option<crate::Record<crate::ProductStore>>, SqliteJournalError> {
        let key_bytes = surface_key_bytes(key).map_err(|error| SqliteJournalError::Integrity {
            detail: format!("surface key encoding failed: {error:?}"),
        })?;
        let Some((seq, op, _)) = self.surface_key_address(&key_bytes)? else {
            return Ok(None);
        };
        Ok(Some(reader.read_record_at(self, seq, op)?.record().clone()))
    }

    fn approval_counts_match(&self, namespace: &[u8]) -> Result<bool, SqliteJournalError> {
        Ok(self.connection.query_row(
            "SELECT approval_rows = (SELECT count(*) FROM circular_approvals WHERE namespace = ?1)
                AND approval_effects = (SELECT count(*) FROM circular_approval_effects WHERE namespace = ?1)
             FROM circular_namespaces WHERE namespace = ?1",
            [namespace],
            |row| row.get(0),
        )?)
    }

    /// The last ordinal before the proposed boundary and its successor straddle
    /// the cut. Record and observation keys share the writer's increasing allocator.
    pub fn matches_checkpoint_counts(
        &self,
        cut: u64,
        ordinals: u64,
        next_key: u64,
    ) -> Result<bool, SqliteJournalError> {
        if self.indexed_metadata()?.is_none() || ordinals > i64::MAX as u64 {
            return Ok(false);
        }
        if let Some(last) = ordinals.checked_sub(1)
            && self
                .ordinal_address(last)?
                .is_none_or(|(seq, _, _)| seq > cut)
        {
            return Ok(false);
        }
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let prefix_intact: bool = self.connection.query_row(
            "SELECT prefix_invalidated = 0 FROM circular_namespaces WHERE namespace = ?1",
            [&namespace],
            |row| row.get(0),
        )?;
        if !prefix_intact || !self.approval_counts_match(&namespace)? {
            return Ok(false);
        }
        let successor: Option<u64> = self.connection.query_row(
            "SELECT sequence FROM circular_ordinals WHERE namespace=?1 AND ordinal>=?2 ORDER BY ordinal LIMIT 1",
            params![namespace, ordinals], |row| row.get(0),
        ).optional()?;
        if successor.is_some_and(|seq| seq <= cut) {
            return Ok(false);
        }
        let mut found_last = next_key == 0;
        for class in [KEY_CLASS_TX_RECORD, KEY_CLASS_TX_OBSERVATION] {
            if let Some(last) = next_key.checked_sub(1) {
                let sequence: Option<u64> = self.connection.query_row(
                    "SELECT sequence FROM circular_record_keys WHERE namespace=?1 AND key_class=?2 AND key_bytes=?3",
                    params![namespace, class, last.to_be_bytes().as_slice()], |row| row.get(0),
                ).optional()?;
                found_last |= sequence.is_some_and(|seq| seq <= cut);
            }
            let successor: Option<u64> = self.connection.query_row(
                "SELECT sequence FROM circular_record_keys WHERE namespace=?1 AND key_class=?2 AND key_bytes>=?3 ORDER BY key_bytes LIMIT 1",
                params![namespace, class, next_key.to_be_bytes().as_slice()], |row| row.get(0),
            ).optional()?;
            if successor.is_some_and(|seq| seq <= cut) {
                return Ok(false);
            }
        }
        Ok(found_last)
    }

    /// Physical `(sequence, operation, revision)` of zero-based `ordinal`.
    pub fn ordinal_address(
        &self,
        ordinal: u64,
    ) -> Result<Option<(u64, u32, u64)>, SqliteJournalError> {
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let mut statement = self.connection.prepare_cached(
            "SELECT sequence, operation, revision FROM circular_ordinals
             WHERE namespace = ?1 AND ordinal = ?2",
        )?;
        Ok(statement
            .query_row(params![namespace, ordinal], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .optional()?)
    }

    /// Prefix of valid `(ordinal, sequence, operation)` in `[start..end)` up to the first row error.
    pub fn ordinal_addresses_between(
        &self,
        start: u64,
        end: u64,
    ) -> Result<(Vec<(u64, u64, u32)>, Option<SqliteJournalError>), SqliteJournalError> {
        if start >= end {
            return Ok((Vec::new(), None));
        }
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let mut statement = self.connection.prepare_cached(
            "SELECT ordinal, sequence, operation FROM circular_ordinals
             WHERE namespace = ?1 AND ordinal >= ?2 AND ordinal < ?3
             ORDER BY ordinal",
        )?;
        let mut rows = statement.query(params![namespace, start, end])?;
        let mut batch = Vec::new();
        while let Some(row) = rows.next()? {
            match (|| -> rusqlite::Result<(u64, u64, u32)> {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })() {
                Ok(entry) => batch.push(entry),
                Err(error) => return Ok((batch, Some(error.into()))),
            }
        }
        Ok((batch, None))
    }

    /// Exclusive arrival upper bounds `(actor, max_arrival_index + 1)` across `[0..origin)`.
    pub fn arrival_bounds_before(
        &self,
        origin: u64,
    ) -> Result<Vec<(circular_runtime::ActorId, u64)>, SqliteJournalError> {
        if origin == 0 {
            return Ok(Vec::new());
        }
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let mut next_actor = self.connection.prepare_cached(
            "SELECT actor FROM circular_ordinals INDEXED BY circular_ordinals_class
             WHERE namespace = ?1 AND record_class = ?2 AND actor > ?3
             ORDER BY actor ASC LIMIT 1",
        )?;
        let mut max_for_actor = self.connection.prepare_cached(
            "SELECT aux_ordinal FROM circular_ordinals INDEXED BY circular_ordinals_class
             WHERE namespace = ?1 AND record_class = ?2 AND actor = ?3 AND ordinal < ?4
             ORDER BY aux_ordinal DESC LIMIT 1",
        )?;
        let mut bounds = Vec::new();
        let mut prev = Vec::<u8>::new();
        while let Some(actor_bytes) = next_actor
            .query_row(params![namespace, ORDINAL_CLASS_ARRIVAL, prev], |row| {
                row.get::<_, Vec<u8>>(0)
            })
            .optional()?
        {
            if let Some(last) = max_for_actor
                .query_row(
                    params![namespace, ORDINAL_CLASS_ARRIVAL, actor_bytes, origin],
                    |row| row.get::<_, u64>(0),
                )
                .optional()?
            {
                let actor = decode_actor_bytes(&actor_bytes)?;
                bounds.push((
                    actor,
                    last.checked_add(1)
                        .ok_or_else(|| SqliteJournalError::Integrity {
                            detail: "indexed arrival ordinal overflow".into(),
                        })?,
                ));
            }
            prev = actor_bytes;
        }
        Ok(bounds)
    }

    pub fn arrival_positions_since_before(
        &self,
        actor: &circular_runtime::ActorId,
        from: u64,
        origin: u64,
    ) -> Result<Vec<usize>, SqliteJournalError> {
        if origin == 0 {
            return Ok(Vec::new());
        }
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let actor_bytes = crate::ProductRecordCodec.producer(actor).map_err(|e| {
            SqliteJournalError::Integrity {
                detail: format!("actor identity: {e}"),
            }
        })?;
        let mut statement = self.connection.prepare_cached(
            "SELECT ordinal FROM circular_ordinals INDEXED BY circular_ordinals_class
             WHERE namespace = ?1 AND record_class = ?2 AND actor = ?3
               AND aux_ordinal >= ?4 AND ordinal < ?5
             ORDER BY aux_ordinal, ordinal",
        )?;
        Ok(statement
            .query_map(
                params![namespace, ORDINAL_CLASS_ARRIVAL, actor_bytes, from, origin],
                |row| Ok(row.get::<_, u64>(0)? as usize),
            )?
            .collect::<Result<_, _>>()?)
    }

    pub fn first_arrival_position_before(
        &self,
        actor: &circular_runtime::ActorId,
        from: u64,
        origin: u64,
    ) -> Result<Option<usize>, SqliteJournalError> {
        if origin == 0 {
            return Ok(None);
        }
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let actor_bytes = crate::ProductRecordCodec.producer(actor).map_err(|e| {
            SqliteJournalError::Integrity {
                detail: format!("actor identity: {e}"),
            }
        })?;
        let mut statement = self.connection.prepare_cached(
            "SELECT ordinal FROM circular_ordinals INDEXED BY circular_ordinals_class
             WHERE namespace = ?1 AND record_class = ?2 AND actor = ?3
               AND aux_ordinal >= ?4 AND ordinal < ?5
             ORDER BY aux_ordinal, ordinal LIMIT 1",
        )?;
        Ok(statement
            .query_row(
                params![namespace, ORDINAL_CLASS_ARRIVAL, actor_bytes, from, origin],
                |row| Ok(row.get::<_, u64>(0)? as usize),
            )
            .optional()?)
    }

    /// Commit sequence of the earliest recorded arrival for `actor` at or after `from_index`
    /// within commits `<= through_commit`.
    pub fn first_arrival_commit_since(
        &self,
        actor: &circular_runtime::ActorId,
        from_index: u64,
        through_commit: u64,
    ) -> Result<Option<u64>, SqliteJournalError> {
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let actor_bytes = crate::ProductRecordCodec.producer(actor).map_err(|e| {
            SqliteJournalError::Integrity {
                detail: format!("actor identity: {e}"),
            }
        })?;
        let mut statement = self.connection.prepare_cached(
            "SELECT o.sequence FROM circular_ordinals o INDEXED BY circular_ordinals_class
             WHERE o.namespace = ?1 AND o.record_class = ?2 AND o.actor = ?3
               AND o.aux_ordinal >= ?4 AND o.sequence <= ?5
             ORDER BY o.aux_ordinal ASC LIMIT 1",
        )?;
        Ok(statement
            .query_row(
                params![
                    namespace,
                    ORDINAL_CLASS_ARRIVAL,
                    actor_bytes,
                    from_index,
                    through_commit
                ],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Physical `(sequence, operation)` of a specific `(actor, arrival_index)` at or before `through_commit`.
    pub fn arrival_commit_at(
        &self,
        actor: &circular_runtime::ActorId,
        arrival_index: u64,
        through_commit: u64,
    ) -> Result<Option<(u64, u32)>, SqliteJournalError> {
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let actor_bytes = crate::ProductRecordCodec.producer(actor).map_err(|e| {
            SqliteJournalError::Integrity {
                detail: format!("actor identity: {e}"),
            }
        })?;
        let mut statement = self.connection.prepare_cached(
            "SELECT o.sequence, o.operation FROM circular_ordinals o INDEXED BY circular_ordinals_class
             WHERE o.namespace = ?1 AND o.record_class = ?2 AND o.actor = ?3
               AND o.aux_ordinal = ?4 AND o.sequence <= ?5
             LIMIT 1",
        )?;
        Ok(statement
            .query_row(
                params![
                    namespace,
                    ORDINAL_CLASS_ARRIVAL,
                    actor_bytes,
                    arrival_index,
                    through_commit
                ],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    pub fn emission_positions_between_before(
        &self,
        producer: &circular_runtime::ActorId,
        from: u64,
        end: u64,
        origin: u64,
    ) -> Result<Vec<usize>, SqliteJournalError> {
        if origin == 0 || from >= end {
            return Ok(Vec::new());
        }
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let actor_bytes = crate::ProductRecordCodec.producer(producer).map_err(|e| {
            SqliteJournalError::Integrity {
                detail: format!("producer identity: {e}"),
            }
        })?;
        let mut statement = self.connection.prepare_cached(
            "SELECT ordinal FROM circular_ordinals INDEXED BY circular_ordinals_class
             WHERE namespace = ?1 AND record_class = ?2 AND actor = ?3
               AND aux_ordinal >= ?4 AND aux_ordinal < ?5 AND ordinal < ?6
             ORDER BY aux_ordinal, ordinal",
        )?;
        let mut positions: Vec<usize> = statement
            .query_map(
                params![
                    namespace,
                    ORDINAL_CLASS_EMISSION,
                    actor_bytes,
                    from,
                    end,
                    origin
                ],
                |row| Ok(row.get::<_, u64>(0)? as usize),
            )?
            .collect::<Result<_, _>>()?;
        positions.sort_unstable();
        Ok(positions)
    }

    pub fn outlet_heads_by_port_before(
        &self,
        producer: &circular_runtime::ActorId,
        through: u64,
        origin: u64,
    ) -> Result<std::collections::BTreeMap<Vec<u8>, (u64, usize)>, SqliteJournalError> {
        let mut heads = std::collections::BTreeMap::new();
        if origin == 0 || through == 0 {
            return Ok(heads);
        }
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let actor_bytes = crate::ProductRecordCodec.producer(producer).map_err(|e| {
            SqliteJournalError::Integrity {
                detail: format!("producer identity: {e}"),
            }
        })?;
        let mut next_port = self.connection.prepare_cached(
            "SELECT port FROM circular_ordinals INDEXED BY circular_ordinals_port
             WHERE namespace = ?1 AND record_class = ?2 AND actor = ?3 AND port > ?4
             ORDER BY port ASC LIMIT 1",
        )?;
        let mut last_for_port = self.connection.prepare_cached(
            "SELECT aux_ordinal, ordinal FROM circular_ordinals INDEXED BY circular_ordinals_port
             WHERE namespace = ?1 AND record_class = ?2 AND actor = ?3 AND port = ?4
               AND aux_ordinal < ?5 AND ordinal < ?6
             ORDER BY aux_ordinal DESC, ordinal DESC LIMIT 1",
        )?;
        let mut prev = Vec::<u8>::new();
        while let Some(port_bytes) = next_port
            .query_row(
                params![namespace, ORDINAL_CLASS_EMISSION, actor_bytes, prev],
                |row| row.get::<_, Vec<u8>>(0),
            )
            .optional()?
        {
            if let Some((cause, ordinal)) = last_for_port
                .query_row(
                    params![
                        namespace,
                        ORDINAL_CLASS_EMISSION,
                        actor_bytes,
                        port_bytes,
                        through,
                        origin
                    ],
                    |row| Ok((row.get::<_, u64>(0)?, row.get::<_, u64>(1)? as usize)),
                )
                .optional()?
            {
                heads.insert(port_bytes.clone(), (cause, ordinal));
            }
            prev = port_bytes;
        }
        Ok(heads)
    }

    pub fn inlet_head_before_origin(
        &self,
        actor: &circular_runtime::ActorId,
        port: &circular_core::PortId,
        through: u64,
        origin: u64,
    ) -> Result<Option<usize>, SqliteJournalError> {
        if origin == 0 || through == 0 {
            return Ok(None);
        }
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let actor_bytes = crate::ProductRecordCodec.producer(actor).map_err(|e| {
            SqliteJournalError::Integrity {
                detail: format!("actor identity: {e}"),
            }
        })?;
        let mut statement = self.connection.prepare_cached(
            "SELECT ordinal FROM circular_ordinals INDEXED BY circular_ordinals_port
             WHERE namespace = ?1 AND record_class = ?2 AND actor = ?3 AND port = ?4
               AND aux_ordinal < ?5 AND ordinal < ?6
             ORDER BY aux_ordinal DESC, ordinal DESC LIMIT 1",
        )?;
        Ok(statement
            .query_row(
                params![
                    namespace,
                    ORDINAL_CLASS_ARRIVAL,
                    actor_bytes,
                    port.as_str().as_bytes(),
                    through,
                    origin
                ],
                |row| Ok(row.get::<_, u64>(0)? as usize),
            )
            .optional()?)
    }

    pub fn display_bounds_before(
        &self,
        origin: u64,
    ) -> Result<Vec<(circular_runtime::ActorId, u64)>, SqliteJournalError> {
        if origin == 0 {
            return Ok(Vec::new());
        }
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let mut next_actor = self.connection.prepare_cached(
            "SELECT actor FROM circular_ordinals INDEXED BY circular_ordinals_class
             WHERE namespace = ?1 AND record_class = ?2 AND actor > ?3
             ORDER BY actor ASC LIMIT 1",
        )?;
        let mut max_for_actor = self.connection.prepare_cached(
            "SELECT aux_ordinal FROM circular_ordinals INDEXED BY circular_ordinals_class
             WHERE namespace = ?1 AND record_class = ?2 AND actor = ?3 AND ordinal < ?4
             ORDER BY aux_ordinal DESC LIMIT 1",
        )?;
        let mut bounds = Vec::new();
        let mut prev = Vec::<u8>::new();
        while let Some(actor_bytes) = next_actor
            .query_row(params![namespace, ORDINAL_CLASS_DISPLAY, prev], |row| {
                row.get::<_, Vec<u8>>(0)
            })
            .optional()?
        {
            if let Some(last) = max_for_actor
                .query_row(
                    params![namespace, ORDINAL_CLASS_DISPLAY, actor_bytes, origin],
                    |row| row.get::<_, u64>(0),
                )
                .optional()?
            {
                let actor = decode_actor_bytes(&actor_bytes)?;
                bounds.push((
                    actor,
                    last.checked_add(1)
                        .ok_or_else(|| SqliteJournalError::Integrity {
                            detail: "indexed display ordinal overflow".into(),
                        })?,
                ));
            }
            prev = actor_bytes;
        }
        Ok(bounds)
    }

    pub fn display_positions_since_before(
        &self,
        actor: &circular_runtime::ActorId,
        from: u64,
        origin: u64,
    ) -> Result<Vec<usize>, SqliteJournalError> {
        if origin == 0 {
            return Ok(Vec::new());
        }
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let actor_bytes = crate::ProductRecordCodec.producer(actor).map_err(|e| {
            SqliteJournalError::Integrity {
                detail: format!("display producer identity: {e}"),
            }
        })?;
        let mut statement = self.connection.prepare_cached(
            "SELECT ordinal FROM circular_ordinals INDEXED BY circular_ordinals_class
             WHERE namespace = ?1 AND record_class = ?2 AND actor = ?3
               AND aux_ordinal >= ?4 AND ordinal < ?5
             ORDER BY aux_ordinal, ordinal",
        )?;
        let mut positions: Vec<usize> = statement
            .query_map(
                params![namespace, ORDINAL_CLASS_DISPLAY, actor_bytes, from, origin],
                |row| Ok(row.get::<_, u64>(0)? as usize),
            )?
            .collect::<Result<_, _>>()?;
        positions.sort_unstable();
        Ok(positions)
    }

    pub fn recorded_display_keys_before(
        &self,
        origin: u64,
    ) -> Result<std::collections::BTreeSet<crate::DisplayKey>, SqliteJournalError> {
        let mut keys = std::collections::BTreeSet::new();
        if origin == 0 {
            return Ok(keys);
        }
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let mut next_pair = self.connection.prepare_cached(
            "SELECT actor, port FROM circular_ordinals INDEXED BY circular_ordinals_port
             WHERE namespace = ?1 AND record_class = ?2 AND (actor, port) > (?3, ?4)
             ORDER BY actor ASC, port ASC LIMIT 1",
        )?;
        let mut exists_before = self.connection.prepare_cached(
            "SELECT EXISTS(
                SELECT 1 FROM circular_ordinals INDEXED BY circular_ordinals_port
                WHERE namespace = ?1 AND record_class = ?2 AND actor = ?3 AND port = ?4 AND ordinal < ?5
            )",
        )?;
        let mut prev_actor = Vec::<u8>::new();
        let mut prev_port = Vec::<u8>::new();
        while let Some((actor_bytes, port_bytes)) = next_pair
            .query_row(
                params![namespace, ORDINAL_CLASS_DISPLAY, prev_actor, prev_port],
                |row| Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, Vec<u8>>(1)?)),
            )
            .optional()?
        {
            let before_origin: bool = exists_before.query_row(
                params![
                    namespace,
                    ORDINAL_CLASS_DISPLAY,
                    actor_bytes,
                    port_bytes,
                    origin
                ],
                |row| row.get(0),
            )?;
            if before_origin {
                let key = crate::display_key_from_bytes(&port_bytes).ok_or_else(|| {
                    SqliteJournalError::Integrity {
                        detail: "indexed display key is malformed".into(),
                    }
                })?;
                keys.insert(key);
            }
            prev_actor = actor_bytes;
            prev_port = port_bytes;
        }
        Ok(keys)
    }

    pub fn visit_lifecycle_records_before(
        &self,
        kind: circular_core::BuiltinObservationName,
        end: u64,
        mut visit: impl FnMut(u64, u64, u32) -> Result<(), SqliteJournalError>,
    ) -> Result<(), SqliteJournalError> {
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let mut stmt = self.connection.prepare_cached(
            "SELECT aux_ordinal, sequence, operation FROM circular_ordinals
             WHERE namespace=?1 AND record_class=?2 AND actor=?3 AND aux_ordinal<?4
             ORDER BY aux_ordinal",
        )?;
        let mut rows = stmt.query(params![
            namespace,
            ORDINAL_CLASS_LIFECYCLE,
            [kind.tag()].as_slice(),
            end
        ])?;
        while let Some(row) = rows.next()? {
            visit(row.get(0)?, row.get(1)?, row.get(2)?)?;
        }
        Ok(())
    }

    pub fn lifecycle_positions_of_before(
        &self,
        kind: circular_core::BuiltinObservationName,
        origin: u64,
    ) -> Result<Vec<usize>, SqliteJournalError> {
        if origin == 0 {
            return Ok(Vec::new());
        }
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let actor_bytes = [kind.tag()];
        let mut statement = self.connection.prepare_cached(
            "SELECT ordinal FROM circular_ordinals INDEXED BY circular_ordinals_class
             WHERE namespace = ?1 AND record_class = ?2 AND actor = ?3 AND ordinal < ?4
             ORDER BY aux_ordinal",
        )?;
        Ok(statement
            .query_map(
                params![
                    namespace,
                    ORDINAL_CLASS_LIFECYCLE,
                    actor_bytes.as_slice(),
                    origin
                ],
                |row| Ok(row.get::<_, u64>(0)? as usize),
            )?
            .collect::<Result<_, _>>()?)
    }

    pub fn first_lifecycle_position_before(
        &self,
        kind: circular_core::BuiltinObservationName,
        from: u64,
        origin: u64,
    ) -> Result<Option<usize>, SqliteJournalError> {
        if origin == 0 || from >= origin {
            return Ok(None);
        }
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let actor_bytes = [kind.tag()];
        let mut statement = self.connection.prepare_cached(
            "SELECT ordinal FROM circular_ordinals INDEXED BY circular_ordinals_class
             WHERE namespace = ?1 AND record_class = ?2 AND actor = ?3
               AND aux_ordinal >= ?4 AND ordinal < ?5
             ORDER BY aux_ordinal LIMIT 1",
        )?;
        Ok(statement
            .query_row(
                params![
                    namespace,
                    ORDINAL_CLASS_LIFECYCLE,
                    actor_bytes.as_slice(),
                    from,
                    origin
                ],
                |row| Ok(row.get::<_, u64>(0)? as usize),
            )
            .optional()?)
    }

    pub fn structure_positions_before(&self, end: u64) -> Result<Vec<usize>, SqliteJournalError> {
        if end == 0 {
            return Ok(Vec::new());
        }
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let mut statement = self.connection.prepare_cached(
            "SELECT ordinal FROM circular_ordinals INDEXED BY circular_ordinals_class
             WHERE namespace = ?1 AND record_class = ?2 AND actor = X'' AND ordinal < ?3
             ORDER BY aux_ordinal",
        )?;
        Ok(statement
            .query_map(params![namespace, ORDINAL_CLASS_STRUCTURE, end], |row| {
                Ok(row.get::<_, u64>(0)? as usize)
            })?
            .collect::<Result<_, _>>()?)
    }

    pub fn structure_count_before(&self, end: u64) -> Result<usize, SqliteJournalError> {
        if end == 0 {
            return Ok(0);
        }
        let namespace = self
            .namespace
            .as_deref()
            .map(namespace_envelope_prefix)
            .unwrap_or_default();
        let mut statement = self.connection.prepare_cached(
            "SELECT COUNT(*) FROM circular_ordinals INDEXED BY circular_ordinals_class
             WHERE namespace = ?1 AND record_class = ?2 AND actor = X'' AND ordinal < ?3",
        )?;
        Ok(
            statement.query_row(params![namespace, ORDINAL_CLASS_STRUCTURE, end], |row| {
                Ok(row.get::<_, u64>(0)? as usize)
            })?,
        )
    }
}
