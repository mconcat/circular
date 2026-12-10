
use std::collections::BTreeMap;

use crate::authoring_assembly::projection::AuthoredProjection;
#[cfg(test)]
use circular_core::decode;
use circular_core::{Boundary, Ceilings, Value, encode};
use circular_plan::{
    Anchor as PlanAnchor, AnnotationId, AnnotationKind as PlanAnnotationKind, Config as PlanConfig,
    ConfigRecord as PlanConfigRecord, ConfigValue as PlanConfigValue, DeclaredEdgeId,
    DeclaredScopeSeg, Endpoint as PlanEndpoint, ExportName, Name, NamedActorId, Role as PlanRole,
    ScopeId, ScopeRole as PlanScopeRole, ScopeSeg,
};
#[cfg(test)]
use circular_protocol::DeclarationContentCommand;
use circular_protocol::authoring_snapshot::AuthoringSnapshotEncoder;
#[cfg(test)]
use circular_protocol::authoring_snapshot::{CompactedDeclarationRejection, decode_compacted};
#[cfg(test)]
use circular_protocol::declaration_payload::AddressContext;
use circular_protocol::declaration_payload::{
    AuthoringEnvironment, DeclaredEdgeKey, ExpectedRevision, PlanActorKey, PlanAnnotationKey,
    PlanExportKey, ScopeSegment, decode_environment, decode_scope_identity,
};
use circular_protocol::subscription_payload::{FrameOrigin, SubscriptionFrame};
use sha2::{Digest, Sha256};

use super::delta_rows::{self, RowKey};
use super::fold::EditCandidate;
use super::rejection::{
    Coded, Encoded, EnvironmentSide, FoldRejection, JournalVocabulary, PersistedFault,
};
use super::tables::Delta;
use super::verb::ContentVerb;
use circular_core::{CodecError, DuplicateKeyError};

#[derive(Clone, Debug, PartialEq)]
pub enum JournalEntryRejection {
    UnknownVocabulary(JournalVocabulary),
    Corrupt(FoldRejection),
}

impl From<FoldRejection> for JournalEntryRejection {
    fn from(rejection: FoldRejection) -> Self {
        Self::Corrupt(rejection)
    }
}

impl From<PersistedFault> for JournalEntryRejection {
    fn from(fault: PersistedFault) -> Self {
        Self::Corrupt(fault.into())
    }
}

impl std::fmt::Display for JournalEntryRejection {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownVocabulary(name) => name.fmt(formatter),
            Self::Corrupt(rejection) => rejection.fmt(formatter),
        }
    }
}

#[derive(Clone, Debug)]
pub struct AuthoringState {
    creation: ProjectCreation,
    name: Option<String>,
    retired: bool,
    current: EditCandidate,
    environment: AuthoringEnvironment,
    revisions: BTreeMap<Vec<ScopeSegment>, RecordedRevision>,
    cursor: u64,
    last: Option<DurableCommit>,
}

#[derive(Clone, Debug, PartialEq)]
struct RecordedRevision {
    authoring: Vec<u8>,
    topology: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct EditBracket {
    pub commit_id: Vec<u8>,
    pub expected_revision: Option<ExpectedRevision>,
    pub expected_environment: AuthoringEnvironment,
}

#[derive(Clone, Debug)]
pub struct DurableCommit {
    pub cursor: u64,
    pub(crate) commit_id: Vec<u8>,
    pub(crate) request_digest: Vec<u8>,
    pub(crate) target: Vec<ScopeSegment>,
    pub(crate) revisions: Vec<RevisionRecord>,
    pub(crate) commands: Vec<Value>,
    pub terminal: Value,
}

#[derive(Clone, Debug)]
pub(crate) struct RevisionRecord {
    pub(crate) scope: Vec<ScopeSegment>,
    pub(crate) authoring_before: Option<Vec<u8>>,
    pub(crate) authoring_after: Option<Vec<u8>>,
    pub(crate) topology_before: Option<Vec<u8>>,
    pub(crate) topology_after: Option<Vec<u8>>,
}

#[derive(Debug)]
pub struct Promotion {
    pub plan: AuthoredProjection,
    pub ports: crate::ResolvedRevisionPorts,
    pub graph: Result<crate::run_graph::RunGraph, crate::run_graph::GraphError>,
    pub revision: Vec<u8>,
    pub cursor: u64,
    pub terminal: Option<Value>,
}

#[derive(Clone, Debug)]
pub struct AuthoringSnapshot {
    pub scope: Vec<ScopeSegment>,
    pub authoring_revision: Option<Vec<u8>>,
    pub topology_revision: Option<Vec<u8>>,
    pub cursor: u64,
    pub environment: AuthoringEnvironment,
    pub items: Vec<Value>,
}

#[must_use]
pub fn genesis_environment() -> AuthoringEnvironment {
    AuthoringEnvironment {
        declaration_schema: vec![0x01],
        spec_set: vec![0x03],
    }
}

pub type ProjectCreation = circular_store::ProductCreation;

const EDIT_ENTRY_FIELD: &str = "edit";

#[cfg(test)]
#[must_use]
pub fn creation_for_test() -> ProjectCreation {
    ProjectCreation {
        project: [0x64; 32],
        environment: genesis_environment(),
    }
}

#[cfg(test)]
impl Default for AuthoringState {
    fn default() -> Self {
        Self::created(&creation_for_test())
    }
}

impl AuthoringState {
    #[must_use]
    pub fn created(creation: &ProjectCreation) -> Self {
        Self {
            creation: creation.clone(),
            name: None,
            retired: false,
            current: EditCandidate::open(Vec::new()).expect("project root is authorable"),
            environment: creation.environment.clone(),
            revisions: BTreeMap::new(),
            cursor: 0,
            last: None,
        }
    }
    pub(crate) fn creation(&self) -> &ProjectCreation {
        &self.creation
    }
    pub(crate) fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }
    pub(crate) fn retired(&self) -> bool {
        self.retired
    }
    pub(crate) fn rename(&mut self, name: Option<String>) {
        self.name = name;
    }
    pub(crate) fn retire(&mut self) {
        self.retired = true;
    }
}

impl AuthoringState {
    pub fn target_candidate(
        &self,
        target: Vec<ScopeSegment>,
    ) -> Result<EditCandidate, FoldRejection> {
        let mut candidate = EditCandidate::open(target.clone())?;
        candidate.target_role = if target.is_empty() {
            Some(circular_protocol::declaration_payload::ScopeRole::Concrete)
        } else {
            self.current
                .tables
                .scopes()
                .get(&target)
                .map(|declaration| declaration.role)
        };
        candidate.tables = self.current.tables.restrict(&target);
        Ok(candidate)
    }

    pub fn validate(
        &self,
        candidate: EditCandidate,
        delta: &Delta,
    ) -> Result<(Promotion, EditCandidate), FoldRejection> {
        let mut staged = self.clone();
        let (promotion, commit) = staged.promote_transition(
            self,
            candidate,
            EditBracket {
                commit_id: Vec::new(),
                expected_revision: None,
                expected_environment: self.environment.clone(),
            },
        )?;
        frames_fit(&commit, &promotion.plan, delta)?;
        Ok((promotion, staged.current))
    }

    pub fn promote_commit(
        &mut self,
        candidate: EditCandidate,
        bracket: EditBracket,
        request_digest: Vec<u8>,
    ) -> Result<Promotion, FoldRejection> {
        self.check_baseline(
            &candidate.target,
            bracket.expected_revision.as_ref(),
            &bracket.expected_environment,
        )?;
        let mut staged = self.clone();
        let (promotion, mut commit) = staged.promote_transition(self, candidate, bracket)?;
        commit.request_digest = request_digest;
        staged.record_transition(commit);
        *self = staged;
        Ok(promotion)
    }

    pub(crate) fn promote_edit(
        &mut self,
        before: &Self,
        candidate: EditCandidate,
        bracket: EditBracket,
        delta: &Delta,
    ) -> Result<Promotion, FoldRejection> {
        let (promotion, commit) = self.promote_transition(before, candidate, bracket)?;
        frames_fit(&commit, &promotion.plan, delta)?;
        self.record_transition(commit);
        Ok(promotion)
    }

    fn promote_transition(
        &mut self,
        before: &Self,
        candidate: EditCandidate,
        bracket: EditBracket,
    ) -> Result<(Promotion, DurableCommit), FoldRejection> {
        let EditBracket {
            commit_id,
            expected_revision: _,
            expected_environment: opening_environment,
        } = bracket;
        let target = candidate.target.clone();
        let authored_scopes = candidate.authored_scopes.clone();
        let replaces_environment = candidate.replacement_environment.is_some();
        let commands = candidate.accepted_commands.clone();
        let promotion = self.promote_inner(before, candidate)?;
        let environment_after = self.environment.clone();
        let revisions = revision_records(
            before,
            self,
            &promotion.plan,
            &target,
            &authored_scopes,
            replaces_environment,
        )?;
        let terminal = commit_metadata_value(
            promotion.cursor,
            &target,
            &revisions,
            &opening_environment,
            &environment_after,
        )?;
        let commit = DurableCommit {
            cursor: promotion.cursor,
            commit_id,
            request_digest: Vec::new(),
            target,
            revisions,
            commands,
            terminal: terminal.clone(),
        };
        Ok((
            Promotion {
                terminal: Some(terminal),
                ..promotion
            },
            commit,
        ))
    }

    fn record_transition(&mut self, commit: DurableCommit) {
        for record in &commit.revisions {
            match (&record.authoring_after, &record.topology_after) {
                (Some(authoring), Some(topology)) => {
                    self.revisions.insert(
                        record.scope.clone(),
                        RecordedRevision {
                            authoring: authoring.clone(),
                            topology: topology.clone(),
                        },
                    );
                }
                _ => {
                    self.revisions.remove(&record.scope);
                }
            }
        }
        self.last = Some(commit);
    }

    fn promote_inner(
        &mut self,
        before: &Self,
        candidate: EditCandidate,
    ) -> Result<Promotion, FoldRejection> {
        self.replace_target(candidate.clone());
        if let Some(replacement) = &candidate.replacement_environment {
            self.environment = replacement.clone();
        }
        let plan = self.current.assemble()?;
        before.refuse_touched(self, &plan)?;
        let graph = crate::run_graph::flatten(&plan);
        let ports = crate::ResolvedRevisionPorts::resolve(
            &plan,
            graph.as_ref(),
            crate::actor_registry::RegistryProfile::Published,
        )
        .map_err(|error| FoldRejection::Registry(Box::new(error)))?;
        candidate.check_target_boundary()?;
        let revision = revision_digest(
            b"circular.authoring-revision.v1\0",
            &self.environment,
            &self.revision_plan_items(&plan, &[], true)?,
        )?;
        self.cursor = self
            .cursor
            .checked_add(1)
            .ok_or(FoldRejection::CursorExhausted)?;
        let promotion = Promotion {
            plan,
            ports,
            graph,
            revision,
            cursor: self.cursor,
            terminal: None,
        };
        Ok(promotion)
    }

    fn refuse_touched(
        &self,
        staged: &Self,
        plan: &crate::authoring_assembly::projection::AuthoredProjection,
    ) -> Result<(), FoldRejection> {
        if plan.refused().is_empty() {
            return Ok(());
        }
        let before = &self.current;
        let mut before_expanded = None;
        for refused in plan.refused().values() {
            let recorded = match before.tables().actors().get(&refused.key) {
                Some(declaration) => {
                    Some((declaration.clone(), before.actor_generation(&refused.key)))
                }
                None => before_expanded
                    .get_or_insert_with(|| before.expanded_templates().ok())
                    .as_ref()
                    .and_then(|expanded: &EditCandidate| {
                        expanded
                            .tables()
                            .actors()
                            .get(&refused.key)
                            .map(|declaration| {
                                (declaration.clone(), expanded.actor_generation(&refused.key))
                            })
                    }),
            };
            if recorded != Some((refused.declaration.clone(), refused.generation)) {
                return Err(refused.rejection.clone());
            }
        }
        for (key, edge) in staged.current.tables().edges() {
            if before.tables().edges().get(key) == Some(edge) {
                continue;
            }
            for endpoint in [&edge.from.0, &edge.to.0] {
                if let Some(refused) = plan
                    .refused()
                    .values()
                    .find(|refused| &refused.key == endpoint)
                {
                    return Err(refused.rejection.clone());
                }
            }
        }
        Ok(())
    }

    #[must_use]
    pub fn request_digest(verb: u8, payload: &[u8]) -> Vec<u8> {
        let mut digest = Sha256::new();
        digest.update(b"circular.authoring-request.v1\0");
        digest.update([verb]);
        digest.update((payload.len() as u64).to_be_bytes());
        digest.update(payload);
        digest.finalize().to_vec()
    }

    #[must_use]
    pub const fn last_commit(&self) -> Option<&DurableCommit> {
        self.last.as_ref()
    }

    #[must_use]
    pub fn scope_exists(&self, scope: &[ScopeSegment]) -> bool {
        scope.is_empty() || self.current.tables.scopes().contains(&scope.to_vec())
    }

    #[must_use]
    pub fn revision(&self) -> Option<&[u8]> {
        self.revisions
            .get::<[ScopeSegment]>(&[])
            .map(|recorded| recorded.authoring.as_slice())
    }

    #[must_use]
    pub const fn cursor(&self) -> u64 {
        self.cursor
    }

    #[must_use]
    pub fn environment(&self) -> &AuthoringEnvironment {
        &self.environment
    }

    #[must_use]
    pub fn current(&self) -> &EditCandidate {
        &self.current
    }

    /// Rebuilds the runtime consumer from committed declarations, never a AuthoredProjection DTO.
    pub fn current_plan(&self) -> Result<AuthoredProjection, FoldRejection> {
        self.current.assemble()
    }

    /// Materializes the compacted reconstructive subset of the existing
    /// declaration union at one immutable consistency cut.
    pub fn snapshot(&self, scope: Vec<ScopeSegment>) -> Result<AuthoringSnapshot, FoldRejection> {
        let environment = self.environment.clone();
        if !scope.is_empty() && !self.current.tables.scopes().contains(&scope) {
            return Err(FoldRejection::SnapshotScopeMissing);
        }

        let items = self.materialize_items(&scope, true)?;
        let authoring_revision = self.recorded_revision(&scope, true)?.map(<[u8]>::to_vec);
        let topology_revision = self.recorded_revision(&scope, false)?.map(<[u8]>::to_vec);

        Ok(AuthoringSnapshot {
            scope,
            authoring_revision,
            topology_revision,
            cursor: self.cursor,
            environment,
            items,
        })
    }

    pub fn delta_rows(
        plan: &AuthoredProjection,
        delta: &Delta,
        scope: &[ScopeSegment],
    ) -> Result<Vec<Value>, FoldRejection> {
        materialize_keyed_items(plan, scope, true, Some(delta))
    }

    /// Encodes only the latest committed edit for the append-only authoring
    /// journal.  There is no whole-state shape to encode: the journal is the
    /// only durable authoring fact and every entry is one accepted edit.
    pub fn journal_edit_value(&self) -> Result<Value, FoldRejection> {
        let commit = self.last.as_ref().ok_or(FoldRejection::NoCommittedEdit)?;
        Value::object([
            ("entry_version", Value::Int(AUTHORING_JOURNAL_ENTRY_VERSION)),
            (EDIT_ENTRY_FIELD, commit_value(commit)?),
        ])
        .map_err(encode_error(Encoded::JournalEdit))
    }

    pub fn fold_journal_entry(
        previous: Self,
        entry: Value,
    ) -> Result<(Self, Delta), JournalEntryRejection> {
        replay_commit(previous, decode_journal_edit(entry)?)
    }

    pub(crate) fn fold_edit(
        previous: Self,
        edit: circular_protocol::declaration_payload::Edit,
        revision: u64,
        transitions: &Value,
        terminal: Value,
    ) -> Result<(Self, Delta), String> {
        let (cursor, target, revisions, _, _) =
            decode_commit_metadata(&terminal).map_err(|error| error.to_string())?;
        let recorded = Value::Array(
            revisions
                .iter()
                .map(revision_record_value)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| error.to_string())?,
        );
        if cursor != revision || target != edit.scope || &recorded != transitions {
            return Err("edit disposition and its transition disagree".into());
        }
        let commands = edit
            .commands
            .into_iter()
            .map(|command| {
                let command = circular_protocol::declaration_payload::decode_edit_command(command)
                    .map_err(|error| error.to_string())?;
                super::verb::accepted_item(command.verb, &command.body)
                    .map_err(|error| error.to_string())
            })
            .collect::<Result<Vec<_>, String>>()?;
        replay_transition(
            previous,
            DurableCommit {
                cursor,
                commit_id: edit.commit_id,
                request_digest: Vec::new(),
                target,
                revisions,
                commands,
                terminal,
            },
        )
        .map_err(|error| error.to_string())
    }

    pub(crate) fn edit_transitions(&self) -> Result<Value, FoldRejection> {
        let commit = self
            .last
            .as_ref()
            .expect("a promoted edit has a transition");
        commit
            .revisions
            .iter()
            .map(revision_record_value)
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array)
    }

    fn materialize_items(
        &self,
        scope: &[ScopeSegment],
        include_presentation_and_annotation: bool,
    ) -> Result<Vec<Value>, FoldRejection> {
        let plan = self.current.assemble()?;
        materialize_plan_items(&plan, scope, include_presentation_and_annotation)
    }

    fn revision_items(
        &self,
        scope: &[ScopeSegment],
        include_presentation_and_annotation: bool,
        plan: Option<&AuthoredProjection>,
    ) -> Result<Vec<Value>, FoldRejection> {
        let assembled;
        let plan = match plan {
            Some(plan) => plan,
            None => {
                assembled = self.current.assemble()?;
                &assembled
            }
        };
        self.revision_plan_items(plan, scope, include_presentation_and_annotation)
    }

    fn revision_plan_items(
        &self,
        plan: &AuthoredProjection,
        scope: &[ScopeSegment],
        include_presentation_and_annotation: bool,
    ) -> Result<Vec<Value>, FoldRejection> {
        let mut items = materialize_plan_items(plan, scope, include_presentation_and_annotation)?;
        items.extend(self.generation_values(scope)?);
        Ok(items)
    }

    fn generation_values(&self, scope: &[ScopeSegment]) -> Result<Vec<Value>, FoldRejection> {
        let mut values = self
            .current
            .tables
            .generations()
            .iter()
            .filter(|(key, generation)| generation.get() != 0 && is_at_or_below(&key.scope, scope))
            .map(|(key, generation)| {
                Value::object([
                    (
                        "generation",
                        Value::Bytes(generation.get().to_be_bytes().to_vec()),
                    ),
                    (
                        "actor",
                        circular_protocol::boundary_port::encode_boundary_actor_key(key)
                            .map_err(FoldRejection::BoundaryActorKey)?,
                    ),
                ])
                .map_err(encode_error(Encoded::ActorGenerationFact))
            })
            .collect::<Result<Vec<_>, _>>()?;
        sort_values(&mut values)?;
        Ok(values)
    }

    fn recorded_revision(
        &self,
        scope: &[ScopeSegment],
        authoring: bool,
    ) -> Result<Option<&[u8]>, FoldRejection> {
        match self.revisions.get(scope) {
            Some(recorded) => Ok(Some(if authoring {
                recorded.authoring.as_slice()
            } else {
                recorded.topology.as_slice()
            })),
            None if self.has_revision(scope) => Err(PersistedFault::CommitWithoutRevision {
                scope: scope.to_vec(),
            }
            .into()),
            None => Ok(None),
        }
    }

    fn has_revision(&self, scope: &[ScopeSegment]) -> bool {
        self.cursor != 0 && self.scope_exists(scope)
    }

    fn computed_revision(
        &self,
        scope: &[ScopeSegment],
        include_presentation_and_annotation: bool,
        plan: Option<&AuthoredProjection>,
    ) -> Result<Option<Vec<u8>>, FoldRejection> {
        if !self.has_revision(scope) {
            return Ok(None);
        }
        let environment = &self.environment;
        let items = self.revision_items(scope, include_presentation_and_annotation, plan)?;
        revision_digest(
            if include_presentation_and_annotation {
                b"circular.authoring-revision.v1\0"
            } else {
                b"circular.topology-revision.v1\0"
            },
            environment,
            &items,
        )
        .map(Some)
    }

    pub(crate) fn check_baseline(
        &self,
        target: &[ScopeSegment],
        expected_revision: Option<&ExpectedRevision>,
        opening_environment: &AuthoringEnvironment,
    ) -> Result<(), FoldRejection> {
        if let Some(expected) = expected_revision {
            let current = self.recorded_revision(target, true)?.map(<[u8]>::to_vec);
            match (expected, &current) {
                (ExpectedRevision::Absent, None) => {}
                (ExpectedRevision::At(bytes), Some(current)) if bytes == current => {}
                (ExpectedRevision::Absent | ExpectedRevision::At(_), _) => {
                    return Err(FoldRejection::RevisionConflict {
                        expected: expected.clone(),
                        current: current.map_or(ExpectedRevision::Absent, ExpectedRevision::At),
                    });
                }
            }
        }
        if &self.environment != opening_environment {
            return Err(FoldRejection::EnvironmentChanged);
        }
        Ok(())
    }

    fn replace_target(&mut self, candidate: EditCandidate) {
        let target = candidate.target.clone();
        self.current.tables.splice(&target, candidate.tables);
    }
}

#[derive(Default)]
struct ReconstructionItems {
    scopes: Vec<(RowKey, Value)>,
    actors: Vec<(RowKey, Value)>,
    flags: Vec<(RowKey, Value)>,
    edges: Vec<(RowKey, Value)>,
    exports: Vec<(RowKey, Value)>,
    annotations: Vec<(RowKey, Value)>,
    presentations: Vec<(RowKey, Value)>,
}

fn materialize_plan_items(
    plan: &AuthoredProjection,
    scope: &[ScopeSegment],
    include_presentation_and_annotation: bool,
) -> Result<Vec<Value>, FoldRejection> {
    materialize_keyed_items(plan, scope, include_presentation_and_annotation, None)
}

fn materialize_keyed_items(
    plan: &AuthoredProjection,
    scope: &[ScopeSegment],
    include_presentation_and_annotation: bool,
    delta: Option<&Delta>,
) -> Result<Vec<Value>, FoldRejection> {
    let encoder = AuthoringSnapshotEncoder::new(if delta.is_some() { &[] } else { scope });
    let mut items = ReconstructionItems::default();
    let mut templates = Vec::new();
    let mut visit = |layer: &AuthoredProjection,
                     layer_scope: &[ScopeSegment],
                     key: Option<&RowKey>|
     -> Result<bool, FoldRejection> {
        let mut found = false;
        let mut emit = |phase: &mut Vec<_>, row, item| {
            phase.push((row, item));
            found = true;
        };
        let scope_row = RowKey::Scope(layer_scope.to_vec());
        if scope_row.within(scope) && key.is_none_or(|key| key == &scope_row) {
            let declaration = scope_declaration_from_plan(layer.declaration());
            let item = encoder
                .upsert_scope(layer_scope, &declaration)
                .map_err(FoldRejection::SnapshotEncode)?;
            emit(&mut items.scopes, scope_row, item);
        }
        for (actor, declaration) in selected_entries(layer.graph().actors(), key, |row| match row {
            RowKey::Actor(actor) => {
                circular_runtime::product_identity::named_actor_from_wire(actor).ok()
            }
            _ => None,
        }) {
            let key = authored_actor_from_plan(actor)?;
            let item = encoder
                .upsert_actor(&key, &actor_declaration_from_plan(declaration)?)
                .map_err(FoldRejection::SnapshotEncode)?;
            emit(&mut items.actors, RowKey::Actor(key.clone()), item);
            if delta.is_some() || declaration.flags() != circular_plan::ActorFlags::default() {
                let flags = encoder
                    .set_flags(&key, declaration.flags())
                    .map_err(FoldRejection::SnapshotEncode)?;
                emit(&mut items.flags, RowKey::Actor(key), flags);
            }
        }
        for (_, declaration) in selected_entries(layer.graph().edges(), key, |row| {
            let RowKey::Edge(key) = row else { return None };
            let edge = circular_protocol::declaration_payload::EdgeKey::Declared(key.clone());
            match circular_runtime::product_identity::edge_from_wire(&edge).ok()? {
                circular_plan::EdgeId::Declared { from, to, ordinal } => {
                    Some(DeclaredEdgeId::derive(from, to, ordinal))
                }
                _ => None,
            }
        }) {
            let declaration = edge_declaration_from_plan(declaration)?;
            let key = DeclaredEdgeKey {
                from: declaration.from.clone(),
                to: declaration.to.clone(),
                ordinal: declaration.ordinal,
            };
            let item = encoder
                .upsert_edge(&declaration)
                .map_err(FoldRejection::SnapshotEncode)?;
            emit(&mut items.edges, RowKey::Edge(key), item);
        }
        for (name, declaration) in selected_entries(layer.exports(), key, |row| match row {
            RowKey::Export(key) => Some(ExportName::new(Name::from_normalized(key.local.as_str()))),
            _ => None,
        }) {
            let key = PlanExportKey {
                scope: layer_scope.to_vec(),
                local: name.name().as_str().to_owned(),
            };
            let item = encoder
                .upsert_export(&key, &export_declaration_from_plan(declaration)?)
                .map_err(FoldRejection::SnapshotEncode)?;
            emit(&mut items.exports, RowKey::Export(key), item);
        }
        if include_presentation_and_annotation {
            for (name, declaration) in selected_entries(layer.annotations(), key, |row| match row {
                RowKey::Annotation(key) => {
                    Some(AnnotationId::new(Name::from_normalized(key.local.as_str())))
                }
                _ => None,
            }) {
                let key = PlanAnnotationKey {
                    scope: layer_scope.to_vec(),
                    local: name.name().as_str().to_owned(),
                };
                let item = encoder
                    .upsert_annotation(&key, &annotation_declaration_from_plan(declaration)?)
                    .map_err(FoldRejection::SnapshotEncode)?;
                emit(&mut items.annotations, RowKey::Annotation(key), item);
            }
            for (owner, presentation) in selected_entries(layer.presentation(), key, |row| {
                let RowKey::Presentation(owner) = row else {
                    return None;
                };
                owner
                    .clone()
                    .try_map(
                        |actor| circular_runtime::product_identity::named_actor_from_wire(&actor),
                        |note| Ok(AnnotationId::new(Name::from_normalized(note.local))),
                    )
                    .ok()
            }) {
                let key = owner.clone().try_map(
                    |actor| authored_actor_from_plan(&actor),
                    |note| {
                        Ok(PlanAnnotationKey {
                            scope: layer_scope.to_vec(),
                            local: note.name().as_str().to_owned(),
                        })
                    },
                )?;
                let item = encoder
                    .set_presentation(&key, &presentation_declaration_from_plan(presentation)?)
                    .map_err(FoldRejection::SnapshotEncode)?;
                emit(&mut items.presentations, RowKey::Presentation(key), item);
            }
        }
        if layer_scope.is_empty() {
            for (name, template) in selected_entries(layer.templates(), key, |row| match row {
                RowKey::Template(name) => Some(name.clone()),
                _ => None,
            }) {
                let item = encoder
                    .upsert_template(name.as_str(), &template.commands())
                    .map_err(FoldRejection::SnapshotEncode)?;
                templates.push((name.clone(), item));
                found = true;
            }
        }
        Ok(found)
    };
    let mut rows = if let Some(delta) = delta {
        let gone = delta_rows::materialize_reached(delta, scope, |key| {
            match authored_layer_at(plan, key.layer()) {
                Some((layer, _)) => visit(layer, key.layer(), Some(key)),
                None => Ok(false),
            }
        })?;
        templates.sort_by(|left, right| left.0.cmp(&right.0));
        gone
    } else {
        if let Some((layer, id)) = authored_layer_at(plan, scope) {
            visit_authored_layers(layer, id, &mut |layer, id| {
                visit(layer, &authored_scope_from_plan(id)?, None).map(drop)
            })?;
        }
        Vec::new()
    };
    let ReconstructionItems {
        mut scopes,
        mut actors,
        mut flags,
        mut edges,
        mut exports,
        mut annotations,
        mut presentations,
    } = items;
    let mut items: Vec<_> = templates
        .into_iter()
        .map(|(name, item)| (RowKey::Template(name), item))
        .collect();
    for phase in [
        &mut scopes,
        &mut actors,
        &mut flags,
        &mut edges,
        &mut exports,
        &mut annotations,
        &mut presentations,
    ] {
        sort_items(phase)?;
        items.append(phase);
    }
    for (key, item) in items {
        rows.push(if delta.is_some() {
            key.put(item)?
        } else {
            item
        });
    }
    Ok(rows)
}

fn selected_entries<'a, K: Ord, V>(
    entries: &'a BTreeMap<K, V>,
    key: Option<&RowKey>,
    local: impl FnOnce(&RowKey) -> Option<K>,
) -> impl Iterator<Item = (&'a K, &'a V)> {
    let (all, one) = match key {
        None => (Some(entries.iter()), None),
        Some(key) => (None, local(key).and_then(|key| entries.get_key_value(&key))),
    };
    all.into_iter().flatten().chain(one)
}

fn visit_authored_layers(
    layer: &AuthoredProjection,
    id: ScopeId,
    visit: &mut impl FnMut(&AuthoredProjection, &ScopeId) -> Result<(), FoldRejection>,
) -> Result<(), FoldRejection> {
    for (segment, child) in &layer.graph.scopes {
        if authored_child(layer, &id, segment) {
            let child_id = id
                .append_segment(segment.as_scope_seg())
                .expect("admitted depth");
            visit_authored_layers(child, child_id, visit)?;
        }
    }
    visit(layer, &id)
}

fn authored_layer_at<'a>(
    mut layer: &'a AuthoredProjection,
    path: &[ScopeSegment],
) -> Option<(&'a AuthoredProjection, ScopeId)> {
    let mut id = ScopeId::root();
    for segment in path {
        let ScopeSegment::Child(local) = segment else {
            return None;
        };
        let segment = DeclaredScopeSeg::child(Name::from_normalized(local.as_str()));
        let child = layer.graph.scopes.get(&segment)?;
        if !authored_child(layer, &id, &segment) {
            return None;
        }
        id = id
            .append_segment(segment.as_scope_seg())
            .expect("admitted depth");
        layer = child;
    }
    Some((layer, id))
}

fn authored_child(layer: &AuthoredProjection, parent: &ScopeId, child: &DeclaredScopeSeg) -> bool {
    let actor = NamedActorId::new(parent.clone(), child.name().clone());
    !layer.graph().actors().get(&actor).is_some_and(|decl| {
        decl.domain()
            .config()
            .to_wire_value()
            .is_ok_and(|config| super::fold::binds_template(*decl.domain().actor_type(), &config))
    })
}

fn authored_scope_from_plan(scope: &ScopeId) -> Result<Vec<ScopeSegment>, FoldRejection> {
    if scope
        .segments()
        .iter()
        .any(|segment| matches!(segment, ScopeSeg::Instance { .. }))
    {
        return Err(FoldRejection::InstanceScopeNotReconstructible);
    }
    Ok(circular_runtime::product_identity::wire_scope(scope))
}

fn authored_actor_from_plan(actor: &NamedActorId) -> Result<PlanActorKey, FoldRejection> {
    authored_scope_from_plan(actor.scope())?;
    Ok(circular_runtime::product_identity::wire_named_actor(actor))
}

fn endpoint_from_plan(endpoint: &PlanEndpoint) -> Result<(PlanActorKey, String), FoldRejection> {
    Ok((
        authored_actor_from_plan(endpoint.actor())?,
        endpoint.port().as_str().to_owned(),
    ))
}

fn scope_declaration_from_plan(
    declaration: &circular_plan::ScopeDeclaration,
) -> circular_protocol::declaration_payload::ScopeDeclaration {
    let role = match declaration.role() {
        PlanScopeRole::Concrete => circular_protocol::declaration_payload::ScopeRole::Concrete,
        PlanScopeRole::Template => circular_protocol::declaration_payload::ScopeRole::Template,
    };
    circular_protocol::declaration_payload::ScopeDeclaration { role }
}

fn actor_declaration_from_plan(
    declaration: &circular_plan::ActorDecl,
) -> Result<circular_protocol::declaration_payload::ActorDeclaration, FoldRejection> {
    Ok(circular_protocol::declaration_payload::ActorDeclaration {
        config_refs: declaration
            .config_refs()
            .iter()
            .map(|reference| {
                Ok(circular_protocol::declaration_payload::ConfigReference {
                    slot: reference.slot.clone(),
                    from: (
                        authored_actor_from_plan(&reference.from.0)?,
                        reference.from.1.clone(),
                    ),
                })
            })
            .collect::<Result<Vec<_>, FoldRejection>>()?,
        actor_type: declaration.domain().actor_type().as_str().to_owned(),
        config: config_from_plan(declaration.domain().config())?,
    })
}

fn config_from_plan(config: &PlanConfig) -> Result<Value, FoldRejection> {
    if config.record().entries().is_empty() {
        return Ok(Value::Null);
    }
    config_record_from_plan(config.record())
}

fn config_record_from_plan(record: &PlanConfigRecord) -> Result<Value, FoldRejection> {
    record.to_wire_value().map_err(FoldRejection::ConfigToWire)
}

fn config_value_from_plan(value: &PlanConfigValue) -> Result<Value, FoldRejection> {
    value.to_wire_value().map_err(FoldRejection::ConfigToWire)
}

fn edge_declaration_from_plan(
    declaration: &circular_plan::EdgeDecl,
) -> Result<circular_protocol::declaration_payload::EdgeDeclaration, FoldRejection> {
    Ok(circular_protocol::declaration_payload::EdgeDeclaration {
        from: endpoint_from_plan(declaration.from())?,
        to: endpoint_from_plan(declaration.to())?,
        ordinal: declaration.ordinal(),
        attrs: declaration.attrs(),
    })
}

fn export_declaration_from_plan(
    declaration: &circular_plan::Export,
) -> Result<circular_protocol::declaration_payload::ExportDeclaration, FoldRejection> {
    let mut roles = circular_protocol::declaration_payload::ExportRoles::default();
    for (role, mount) in declaration.roles() {
        let endpoint = (
            authored_actor_from_plan(mount.actor())?,
            mount.port().as_str().to_owned(),
        );
        match role {
            PlanRole::Request => roles.request = Some(endpoint),
            PlanRole::Progress => roles.progress = Some(endpoint),
            PlanRole::Result => roles.result = Some(endpoint),
            PlanRole::Error => roles.error = Some(endpoint),
        }
    }
    let operations = if declaration
        .operations()
        .config()
        .record()
        .entries()
        .is_empty()
    {
        None
    } else {
        Some(config_from_plan(declaration.operations().config())?)
    };
    let surface = declaration
        .surface()
        .map(config_value_from_plan)
        .transpose()?;
    Ok(circular_protocol::declaration_payload::ExportDeclaration {
        roles,
        operations,
        surface,
    })
}

fn annotation_declaration_from_plan(
    declaration: &circular_plan::Annotation,
) -> Result<circular_protocol::declaration_payload::AnnotationDeclaration, FoldRejection> {
    if !declaration.placement().is_unplaced() {
        return Err(FoldRejection::AnnotationPlacementUncarried);
    }
    let kind = match declaration.kind() {
        PlanAnnotationKind::Note => circular_protocol::declaration_payload::AnnotationKind::Note,
        PlanAnnotationKind::Backdrop => {
            circular_protocol::declaration_payload::AnnotationKind::Backdrop
        }
    };
    let refs = declaration
        .refs()
        .iter()
        .map(authored_actor_from_plan)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(
        circular_protocol::declaration_payload::AnnotationDeclaration {
            kind,
            refs,
            body: declaration.body().as_str().to_owned(),
        },
    )
}

pub(super) fn presentation_declaration_from_plan(
    presentation: &circular_plan::Presentation,
) -> Result<circular_protocol::declaration_payload::Presentation<PlanActorKey>, FoldRejection> {
    let anchor = presentation
        .anchor()
        .map(
            |anchor| -> Result<
                circular_protocol::declaration_payload::Anchor<PlanActorKey>,
                FoldRejection,
            > {
                Ok(match anchor {
                    PlanAnchor::Flow => circular_protocol::declaration_payload::Anchor::Flow,
                    PlanAnchor::Relative { target, relation } => {
                        circular_protocol::declaration_payload::Anchor::Relative {
                            target: authored_actor_from_plan(target)?,
                            relation: *relation,
                        }
                    }
                    PlanAnchor::Align { target, axis } => {
                        circular_protocol::declaration_payload::Anchor::Align {
                            target: authored_actor_from_plan(target)?,
                            axis: *axis,
                        }
                    }
                })
            },
        )
        .transpose()?;
    Ok(circular_protocol::declaration_payload::Presentation {
        label: presentation.label.clone(),
        group: presentation.group.clone(),
        anchor,
        fixed: presentation.fixed,
        size: presentation.size,
        board: presentation.board,
        view: presentation.view.clone(),
        collapsed: presentation.collapsed,
    })
}

const AUTHORING_JOURNAL_ENTRY_VERSION: i64 = 2;

fn decode_journal_edit(value: Value) -> Result<DurableCommit, JournalEntryRejection> {
    let Value::Object(object) = value else {
        return Err(PersistedFault::EntryNotObject.into());
    };
    let mut fields = object.into_map();
    if take_field(&mut fields, "entry_version")? != Value::Int(AUTHORING_JOURNAL_ENTRY_VERSION) {
        return Err(JournalEntryRejection::UnknownVocabulary(
            JournalVocabulary::EntryVersion,
        ));
    }
    let edit = fields.remove(EDIT_ENTRY_FIELD);
    if let Some((unknown, _)) = fields.into_iter().next() {
        return Err(JournalEntryRejection::UnknownVocabulary(
            JournalVocabulary::EntryField(unknown),
        ));
    }
    decode_commit(edit.ok_or(PersistedFault::FieldAbsent {
        field: EDIT_ENTRY_FIELD,
    })?)
}

fn replay_commit(
    mut state: AuthoringState,
    expected: DurableCommit,
) -> Result<(AuthoringState, Delta), JournalEntryRejection> {
    replay_cursor(&state, &expected)?;

    let delta = apply_recorded_transition(&mut state, &expected)?;
    state.record_transition(expected);
    Ok((state, delta))
}

fn replay_transition(
    mut state: AuthoringState,
    expected: DurableCommit,
) -> Result<(AuthoringState, Delta), JournalEntryRejection> {
    replay_cursor(&state, &expected)?;
    let delta = apply_recorded_transition(&mut state, &expected)?;
    state.record_transition(expected);
    Ok((state, delta))
}

fn replay_cursor(
    state: &AuthoringState,
    expected: &DurableCommit,
) -> Result<(), JournalEntryRejection> {
    let next_cursor = state
        .cursor
        .checked_add(1)
        .ok_or(PersistedFault::ReplayCursorExhausted)?;
    if expected.cursor != next_cursor {
        return Err(PersistedFault::ReplayCursorMismatch {
            found: expected.cursor,
            expected: next_cursor,
        }
        .into());
    }
    Ok(())
}

fn apply_recorded_transition(
    state: &mut AuthoringState,
    expected: &DurableCommit,
) -> Result<Delta, JournalEntryRejection> {
    if expected.root_revision().is_none() {
        return Err(PersistedFault::CommitWithoutRevision { scope: Vec::new() }.into());
    }
    let environment = expected.environment_after()?;

    let mut candidate = state.target_candidate(expected.target.clone())?;
    let mut delta = Delta::default();
    for item in &expected.commands {
        let verb = ContentVerb::from_accepted(item)?;
        let applied = candidate
            .apply(&verb)
            .map_err(|rejection| match rejection {
                FoldRejection::MoveToScope(fault) => {
                    PersistedFault::CommandMoveToScope(fault).into()
                }
                rejection => JournalEntryRejection::from(rejection),
            })?;
        delta = delta.then(applied);
    }

    state.replace_target(candidate);
    state.environment = environment;
    state.cursor = expected.cursor;
    Ok(delta)
}

impl DurableCommit {
    pub fn from_journal_entry(value: Value) -> Result<Self, JournalEntryRejection> {
        decode_journal_edit(value)
    }

    pub fn environment_after(&self) -> Result<AuthoringEnvironment, JournalEntryRejection> {
        decode_commit_metadata(&self.terminal).map(|(.., after)| after)
    }

    fn root_revision(&self) -> Option<&[u8]> {
        self.revisions
            .iter()
            .find(|record| record.scope.is_empty())
            .and_then(|record| record.authoring_after.as_deref())
    }

    #[must_use]
    pub fn affects_scope(&self, scope: &[ScopeSegment]) -> bool {
        self.revisions.iter().any(|record| record.scope == scope) || self.replaces_environment()
    }

    fn replaces_environment(&self) -> bool {
        let Value::Object(object) = &self.terminal else {
            return false;
        };
        match (
            object.get("before_environment"),
            object.get("after_environment"),
        ) {
            (Some(before), Some(after)) => before != after,
            _ => false,
        }
    }

    #[must_use]
    pub fn retires_scope(&self, scope: &[ScopeSegment]) -> bool {
        self.revisions.iter().any(|record| {
            record.scope == scope
                && record.authoring_before.is_some()
                && record.authoring_after.is_none()
        })
    }

    pub fn frame(
        &self,
        plan: &AuthoredProjection,
        delta: &Delta,
        scope: &[ScopeSegment],
        pending_after: u64,
        origin: FrameOrigin,
    ) -> Result<SubscriptionFrame, FoldRejection> {
        let rows = AuthoringState::delta_rows(plan, delta, scope)?;
        Ok(SubscriptionFrame::Credit {
            pending_after,
            origin,
            payload: self.frame_value(rows)?,
        })
    }

    pub fn frame_value(&self, delta: Vec<Value>) -> Result<Value, FoldRejection> {
        let edit = Value::object([
            ("commands", Value::Array(self.commands.clone())),
            ("commit_id", Value::Bytes(self.commit_id.clone())),
        ])
        .map_err(encode_error(Encoded::Edit))?;
        Value::object([
            ("delta", Value::Array(delta)),
            ("edit", edit),
            ("metadata", self.terminal.clone()),
        ])
        .map_err(encode_error(Encoded::CommitFrame))
    }
}

fn frames_fit(
    commit: &DurableCommit,
    plan: &AuthoredProjection,
    delta: &Delta,
) -> Result<(), FoldRejection> {
    for revision in &commit.revisions {
        let frame = commit.frame(plan, delta, &revision.scope, 0, FrameOrigin::Live)?;
        if let Err(error) = frame.encode(Ceilings::for_boundary(Boundary::Wire)) {
            let CodecError::CeilingExceeded(ceiling) = error else {
                unreachable!("encoding a Value can only fail on a ceiling");
            };
            return Err(FoldRejection::CommitFrameTooLarge {
                scope: revision.scope.clone(),
                ceiling,
            });
        }
    }
    Ok(())
}

fn take_field(
    fields: &mut std::collections::BTreeMap<String, Value>,
    field: &'static str,
) -> Result<Value, PersistedFault> {
    fields
        .remove(field)
        .ok_or(PersistedFault::FieldAbsent { field })
}

fn bytes_field(value: Value, field: &'static str) -> Result<Vec<u8>, PersistedFault> {
    match value {
        Value::Bytes(bytes) => Ok(bytes),
        _ => Err(PersistedFault::FieldNotBytes { field }),
    }
}

fn non_negative_u64(value: Value, field: &'static str) -> Result<u64, PersistedFault> {
    match value {
        Value::Int(value) if value >= 0 => {
            u64::try_from(value).map_err(|_| PersistedFault::ExceedsU64 { field })
        }
        _ => Err(PersistedFault::NotNonNegativeInt { field }),
    }
}

fn encode_error(what: Encoded) -> impl FnOnce(DuplicateKeyError) -> FoldRejection {
    move |error| FoldRejection::Encode { what, error }
}

fn codec_error(what: Coded) -> impl FnOnce(CodecError) -> FoldRejection {
    move |error| FoldRejection::Codec { what, error }
}

fn commit_value(commit: &DurableCommit) -> Result<Value, FoldRejection> {
    Value::object([
        ("commands", Value::Array(commit.commands.clone())),
        ("commit_id", Value::Bytes(commit.commit_id.clone())),
        (
            "request_digest",
            Value::Bytes(commit.request_digest.clone()),
        ),
        ("terminal", commit.terminal.clone()),
    ])
    .map_err(encode_error(Encoded::Commit))
}

fn decode_commit_metadata(
    terminal: &Value,
) -> Result<
    (
        u64,
        Vec<ScopeSegment>,
        Vec<RevisionRecord>,
        AuthoringEnvironment,
        AuthoringEnvironment,
    ),
    JournalEntryRejection,
> {
    let Value::Object(object) = terminal else {
        return Err(PersistedFault::TerminalNotObject.into());
    };
    let mut fields = object.clone().into_map();
    let environment_after = decode_environment(take_field(&mut fields, "after_environment")?)
        .map_err(|error| PersistedFault::TerminalEnvironment {
            side: EnvironmentSide::After,
            error,
        })?;
    let environment_before = decode_environment(take_field(&mut fields, "before_environment")?)
        .map_err(|error| PersistedFault::TerminalEnvironment {
            side: EnvironmentSide::Before,
            error,
        })?;
    let cursor = non_negative_u64(take_field(&mut fields, "cursor")?, "commit cursor")?;
    let revisions = match take_field(&mut fields, "revisions")? {
        Value::Array(revisions) => revisions
            .into_iter()
            .map(decode_revision_record)
            .collect::<Result<Vec<_>, _>>()?,
        _ => return Err(PersistedFault::TerminalRevisionsNotArray.into()),
    };
    if revisions.is_empty() {
        return Err(PersistedFault::CommitWithoutRevision { scope: Vec::new() }.into());
    }
    let target = decode_scope_identity(take_field(&mut fields, "target_scope")?)
        .map_err(PersistedFault::CommitTarget)?;
    if let Some((unknown, _)) = fields.into_iter().next() {
        return Err(JournalEntryRejection::UnknownVocabulary(
            JournalVocabulary::TerminalField(unknown),
        ));
    }
    Ok((
        cursor,
        target,
        revisions,
        environment_before,
        environment_after,
    ))
}

fn decode_commit(value: Value) -> Result<DurableCommit, JournalEntryRejection> {
    let Value::Object(object) = value else {
        return Err(PersistedFault::CommitNotObject.into());
    };
    let mut fields = object.into_map();
    let commands = match take_field(&mut fields, "commands")? {
        Value::Array(commands) => commands,
        _ => return Err(PersistedFault::CommitCommandsNotArray.into()),
    };
    for command in &commands {
        let Value::Object(command) = command else {
            return Err(PersistedFault::CommandNotObject.into());
        };
        if !matches!(command.get("kind"), Some(Value::String(_))) {
            return Err(PersistedFault::CommandWithoutKind.into());
        }
    }
    let commit_id = bytes_field(take_field(&mut fields, "commit_id")?, "commit_id")?;
    let request_digest = bytes_field(take_field(&mut fields, "request_digest")?, "request_digest")?;
    let terminal = take_field(&mut fields, "terminal")?;
    if let Some((unknown, _)) = fields.into_iter().next() {
        return Err(JournalEntryRejection::UnknownVocabulary(
            JournalVocabulary::CommitField(unknown),
        ));
    }
    let (cursor, target, revisions, environment_before, environment_after) =
        decode_commit_metadata(&terminal)?;
    let expected_terminal = commit_metadata_value(
        cursor,
        &target,
        &revisions,
        &environment_before,
        &environment_after,
    )?;
    if terminal != expected_terminal {
        return Err(PersistedFault::CommitTerminalDisagrees.into());
    }
    Ok(DurableCommit {
        cursor,
        commit_id,
        request_digest,
        target,
        revisions,
        commands,
        terminal,
    })
}

fn decode_current_revision(
    value: Value,
    field: &'static str,
) -> Result<Option<Vec<u8>>, PersistedFault> {
    match value {
        Value::Int(1) => Ok(None),
        Value::Array(mut parts) if parts.len() == 2 => {
            let revision = match parts.pop().expect("length checked") {
                Value::Bytes(bytes) if bytes.len() == 32 => bytes,
                _ => return Err(PersistedFault::RevisionNot32Bytes { field }),
            };
            if parts.pop() != Some(Value::Int(2)) {
                return Err(PersistedFault::RevisionUnknownArm { field });
            }
            Ok(Some(revision))
        }
        _ => Err(PersistedFault::RevisionNotSum { field }),
    }
}

fn decode_revision_record(value: Value) -> Result<RevisionRecord, PersistedFault> {
    let Value::Object(object) = value else {
        return Err(PersistedFault::TransitionNotObject);
    };
    let mut fields = object.into_map();
    let authoring_after = decode_current_revision(
        take_field(&mut fields, "authoring_after")?,
        "authoring_after",
    )?;
    let authoring_before = decode_current_revision(
        take_field(&mut fields, "authoring_before")?,
        "authoring_before",
    )?;
    let scope = decode_scope_identity(take_field(&mut fields, "scope")?)
        .map_err(PersistedFault::TransitionScope)?;
    let topology_after =
        decode_current_revision(take_field(&mut fields, "topology_after")?, "topology_after")?;
    let topology_before = decode_current_revision(
        take_field(&mut fields, "topology_before")?,
        "topology_before",
    )?;
    if let Some((unknown, _)) = fields.into_iter().next() {
        return Err(PersistedFault::TransitionUnknownField { field: unknown });
    }
    if authoring_after.is_some() != topology_after.is_some()
        || authoring_before.is_some() != topology_before.is_some()
    {
        return Err(PersistedFault::CommitWithoutRevision { scope });
    }
    Ok(RevisionRecord {
        scope,
        authoring_before,
        authoring_after,
        topology_before,
        topology_after,
    })
}

#[cfg(test)]
fn fold_snapshot_item(candidate: &mut EditCandidate, item: Value) -> Result<(), String> {
    let kind = match &item {
        Value::Object(object) => match object.get("kind") {
            Some(Value::String(kind)) => kind,
            _ => return Err("persisted declaration item has no String kind".to_owned()),
        },
        _ => return Err("persisted declaration item is not an object".to_owned()),
    };
    let verb = ContentVerb::from_snapshot_item(&item).map_err(|rejection| match rejection {
        CompactedDeclarationRejection::Payload(error) => format!("persisted {kind}: {error:?}"),
        CompactedDeclarationRejection::UnknownKind(kind) => {
            format!("unknown persisted reconstructive command {kind:?}")
        }
    })?;
    candidate
        .apply(&verb)
        .map(drop)
        .map_err(|error| error.to_string())
}

fn is_at_or_below(candidate: &[ScopeSegment], root: &[ScopeSegment]) -> bool {
    candidate.starts_with(root)
}

fn sort_values(values: &mut [Value]) -> Result<(), FoldRejection> {
    sort_by_value_bytes(values, |value| value)
}

fn sort_items(items: &mut [(RowKey, Value)]) -> Result<(), FoldRejection> {
    sort_by_value_bytes(items, |(_, value)| value)
}

fn sort_by_value_bytes<T: Clone>(
    items: &mut [T],
    value: impl Fn(&T) -> &Value,
) -> Result<(), FoldRejection> {
    let mut keyed = items
        .iter()
        .map(|item| {
            let bytes = encode(value(item), Ceilings::for_boundary(Boundary::Identity))
                .map_err(codec_error(Coded::SnapshotItem))?;
            Ok((bytes, item.clone()))
        })
        .collect::<Result<Vec<_>, FoldRejection>>()?;
    keyed.sort_by(|left, right| left.0.cmp(&right.0));
    for (destination, (_, item)) in items.iter_mut().zip(keyed) {
        *destination = item;
    }
    Ok(())
}

fn revision_digest(
    domain: &[u8],
    environment: &AuthoringEnvironment,
    items: &[Value],
) -> Result<Vec<u8>, FoldRejection> {
    let mut digest = Sha256::new();
    digest.update(domain);
    hash_part(&mut digest, &environment.declaration_schema);
    hash_part(&mut digest, &environment.spec_set);
    digest.update(
        u64::try_from(items.len())
            .map_err(|_| FoldRejection::RevisionItemsExceedCounter)?
            .to_be_bytes(),
    );
    for item in items {
        let bytes = encode(item, Ceilings::for_boundary(Boundary::Identity))
            .map_err(codec_error(Coded::RevisionInput))?;
        hash_part(&mut digest, &bytes);
    }
    Ok(digest.finalize().to_vec())
}

fn scope_prefixes(scope: &[ScopeSegment]) -> impl Iterator<Item = Vec<ScopeSegment>> + '_ {
    (0..=scope.len()).map(|len| scope[..len].to_vec())
}

fn push_scope(scopes: &mut Vec<Vec<ScopeSegment>>, scope: Vec<ScopeSegment>) {
    if !scopes.contains(&scope) {
        scopes.push(scope);
    }
}

fn declared_scopes<'a>(
    before: &'a AuthoringState,
    after: &'a AuthoringState,
) -> impl Iterator<Item = &'a Vec<ScopeSegment>> + 'a {
    before
        .current
        .tables
        .scopes()
        .keys()
        .chain(after.current.tables.scopes().keys())
}

fn target_lineage(target: &[ScopeSegment]) -> impl Iterator<Item = Vec<ScopeSegment>> + '_ {
    scope_prefixes(target)
}

fn authoring_event_scopes(
    before: &AuthoringState,
    after: &AuthoringState,
    target: &[ScopeSegment],
    authored_scopes: &[Vec<ScopeSegment>],
    replaces_environment: bool,
) -> Vec<Vec<ScopeSegment>> {
    let mut affected = Vec::new();
    if replaces_environment {
        push_scope(&mut affected, Vec::new());
        for scope in declared_scopes(before, after) {
            push_scope(&mut affected, scope.clone());
        }
        return affected;
    }
    for scope in authored_scopes {
        for prefix in scope_prefixes(scope) {
            push_scope(&mut affected, prefix);
        }
    }
    for scope in target_lineage(target) {
        push_scope(&mut affected, scope);
    }
    affected
}

fn hash_part(digest: &mut Sha256, bytes: &[u8]) {
    digest.update(u64::try_from(bytes.len()).unwrap_or(u64::MAX).to_be_bytes());
    digest.update(bytes);
}

fn revision_records(
    before: &AuthoringState,
    after: &AuthoringState,
    plan: &AuthoredProjection,
    target: &[ScopeSegment],
    authored_scopes: &[Vec<ScopeSegment>],
    replaces_environment: bool,
) -> Result<Vec<RevisionRecord>, FoldRejection> {
    let mut scopes = target_lineage(target).collect::<Vec<_>>();
    for scope in declared_scopes(before, after) {
        push_scope(&mut scopes, scope.clone());
    }
    let mut encoded_scopes = scopes
        .into_iter()
        .map(|scope| {
            let encoded = encode(
                &circular_protocol::authoring_snapshot::scope_identity_value(&scope),
                Ceilings::for_boundary(Boundary::Identity),
            )
            .map_err(codec_error(Coded::RevisionScopeIdentity))?;
            Ok((encoded, scope))
        })
        .collect::<Result<Vec<_>, FoldRejection>>()?;
    encoded_scopes.sort_by(|(left, _), (right, _)| left.cmp(right));
    let scopes = encoded_scopes
        .into_iter()
        .map(|(_, scope)| scope)
        .collect::<Vec<_>>();

    let authored =
        authoring_event_scopes(before, after, target, authored_scopes, replaces_environment);
    let mut records = Vec::new();
    for scope in scopes {
        let authoring_before = before.recorded_revision(&scope, true)?.map(<[u8]>::to_vec);
        let authoring_after = after.computed_revision(&scope, true, Some(plan))?;
        let topology_before = before.recorded_revision(&scope, false)?.map(<[u8]>::to_vec);
        let topology_after = after.computed_revision(&scope, false, Some(plan))?;
        let authoring_changed = authored.contains(&scope);
        let topology_changed = topology_before != topology_after;
        if !authoring_changed && !topology_changed {
            continue;
        }
        let record = RevisionRecord {
            authoring_before,
            authoring_after,
            topology_before,
            topology_after,
            scope,
        };
        records.push(record);
    }
    if records.is_empty() {
        return Err(FoldRejection::NoRevisionTransition);
    }
    Ok(records)
}

fn revision_record_value(record: &RevisionRecord) -> Result<Value, FoldRejection> {
    Value::object([
        (
            "authoring_after",
            circular_protocol::authoring_snapshot::current_revision_value(
                record.authoring_after.as_deref(),
            ),
        ),
        (
            "authoring_before",
            circular_protocol::authoring_snapshot::current_revision_value(
                record.authoring_before.as_deref(),
            ),
        ),
        (
            "scope",
            circular_protocol::authoring_snapshot::scope_identity_value(&record.scope),
        ),
        (
            "topology_after",
            circular_protocol::authoring_snapshot::current_revision_value(
                record.topology_after.as_deref(),
            ),
        ),
        (
            "topology_before",
            circular_protocol::authoring_snapshot::current_revision_value(
                record.topology_before.as_deref(),
            ),
        ),
    ])
    .map_err(encode_error(Encoded::RevisionTransition))
}

fn commit_metadata_value(
    cursor: u64,
    target: &[ScopeSegment],
    revisions: &[RevisionRecord],
    before_environment: &AuthoringEnvironment,
    after_environment: &AuthoringEnvironment,
) -> Result<Value, FoldRejection> {
    let revisions = revisions
        .iter()
        .map(revision_record_value)
        .collect::<Result<Vec<_>, _>>()?;
    Value::object([
        (
            "after_environment",
            circular_protocol::authoring_snapshot::environment_value(after_environment)
                .map_err(FoldRejection::SnapshotEncode)?,
        ),
        (
            "before_environment",
            circular_protocol::authoring_snapshot::environment_value(before_environment)
                .map_err(FoldRejection::SnapshotEncode)?,
        ),
        (
            "cursor",
            Value::Int(i64::try_from(cursor).map_err(|_| FoldRejection::CommitCursorExceedsInt)?),
        ),
        ("revisions", Value::Array(revisions)),
        (
            "target_scope",
            circular_protocol::authoring_snapshot::scope_identity_value(target),
        ),
    ])
    .map_err(encode_error(Encoded::CommitMetadata))
}

