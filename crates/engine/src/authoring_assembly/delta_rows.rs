
use circular_core::Value;
use circular_plan::{ActorType, Name};
use circular_protocol::declaration_payload::PresentationOwner;
use circular_protocol::declaration_payload::{
    ActorLocal, DeclaredEdgeKey, EdgeKey, PlanActorKey, PlanAnnotationKey, PlanExportKey,
    ScopeSegment, edge_identity_value, plan_actor_key_value, scope_identity_value,
};

use super::rejection::FoldRejection;
use super::tables::{Change, Delta};
use super::verb::ContentKind;

#[derive(Clone, Debug, PartialEq)]
pub enum RowKey {
    Template(Name),
    Scope(Vec<ScopeSegment>),
    Actor(PlanActorKey),
    Edge(DeclaredEdgeKey),
    Export(PlanExportKey),
    Annotation(PlanAnnotationKey),
    Presentation(PresentationOwner),
}

pub(super) fn layer_within(layer: &[ScopeSegment], scope: &[ScopeSegment]) -> bool {
    layer.starts_with(scope)
}

impl RowKey {
    pub(super) fn within(&self, scope: &[ScopeSegment]) -> bool {
        match self {
            Self::Template(_) => scope.is_empty(),
            Self::Scope(own) if own.len() <= scope.len() => false,
            _ => layer_within(self.layer(), scope),
        }
    }

    pub(super) fn layer(&self) -> &[ScopeSegment] {
        match self {
            Self::Template(_) => &[],
            Self::Scope(own) => own,
            Self::Actor(key) => &key.scope,
            Self::Presentation(key) => key.scope(),
            Self::Edge(key) => &key.from.0.scope,
            Self::Export(key) => &key.scope,
            Self::Annotation(key) => &key.scope,
        }
    }

    fn place(&self) -> (&'static str, Value) {
        let absolute = |identity: Value| Value::array([Value::Int(1), identity]);
        match self {
            Self::Template(name) => ("name", Value::string(name.as_str())),
            Self::Scope(scope) => ("scope", absolute(scope_identity_value(scope))),
            Self::Actor(key) => ("actor", absolute(plan_actor_key_value(key))),
            Self::Presentation(key) => (
                "owner",
                circular_protocol::declaration_payload::presentation_owner_value(
                    key,
                    |key| Ok::<_, std::convert::Infallible>(absolute(plan_actor_key_value(key))),
                    |key| Ok(absolute(local_key_value(&key.scope, &key.local))),
                )
                .unwrap(),
            ),
            Self::Edge(key) => (
                "edge",
                absolute(edge_identity_value(&EdgeKey::Declared(key.clone()))),
            ),
            Self::Export(key) => ("mount", absolute(local_key_value(&key.scope, &key.local))),
            Self::Annotation(key) => (
                "annotation",
                absolute(local_key_value(&key.scope, &key.local)),
            ),
        }
    }

    fn retired_by(&self) -> (ContentKind, Self) {
        let kind = match self {
            Self::Template(_) => ContentKind::RetireTemplate,
            Self::Scope(_) => ContentKind::RetireScope,
            Self::Actor(_) => ContentKind::RetireActor,
            Self::Presentation(PresentationOwner::Actor(key)) => {
                return Self::Actor(key.clone()).retired_by();
            }
            Self::Presentation(PresentationOwner::Annotation(key)) => {
                return Self::Annotation(key.clone()).retired_by();
            }
            Self::Edge(_) => ContentKind::RetireEdge,
            Self::Export(_) => ContentKind::RetireExportMount,
            Self::Annotation(_) => ContentKind::RetireAnnotation,
        };
        (kind, self.clone())
    }

    fn retire(&self) -> Result<Value, FoldRejection> {
        let (kind, owner) = self.retired_by();
        let (field, value) = owner.place();
        Value::object([("kind", Value::string(kind.as_str())), (field, value)])
            .map_err(|error| FoldRejection::SnapshotEncode(format!("delta row: {error:?}")))
    }
}

impl std::fmt::Display for RowKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use circular_core::spelling::{ScopeText, actor};
        match self {
            Self::Template(name) => write!(f, "template `{}`", name.as_str())?,
            Self::Scope(scope) => write!(f, "{}", ScopeText(scope))?,
            Self::Actor(key) => write!(f, "actor `{key}`")?,
            Self::Edge(key) => write!(
                f,
                "wire `{}.{} -> {}.{}`",
                key.from.0, key.from.1, key.to.0, key.to.1
            )?,
            Self::Export(key) => write!(f, "export mount `{key}`")?,
            Self::Annotation(key) => {
                write!(f, "annotation `{}`", actor(&key.scope, &key.local))?;
            }
            Self::Presentation(PresentationOwner::Actor(key)) => {
                write!(f, "presentation of actor `{key}`")?;
            }
            Self::Presentation(PresentationOwner::Annotation(key)) => write!(
                f,
                "presentation of annotation `{}`",
                actor(&key.scope, &key.local)
            )?,
        }
        let whom = match self {
            Self::Presentation(PresentationOwner::Actor(_)) => "the actor",
            Self::Presentation(PresentationOwner::Annotation(_)) => "the annotation",
            _ => "it",
        };
        write!(f, ". Retire {whom} with {}", self.retired_by().0.as_str())
    }
}

impl RowKey {
    pub(super) fn put(&self, item: Value) -> Result<Value, FoldRejection> {
        let (field, value) = self.place();
        let Value::Object(object) = item else {
            return Err(FoldRejection::SnapshotEncode(
                "snapshot item must be an object".to_owned(),
            ));
        };
        let mut fields = object.into_map();
        fields.insert(field.to_owned(), value);
        Ok(Value::Object(fields.into()))
    }
}

pub(super) fn local_key_value(scope: &[ScopeSegment], local: &str) -> Value {
    plan_actor_key_value(&PlanActorKey {
        scope: scope.to_vec(),
        local: ActorLocal::parse(local),
    })
}

fn reach(delta: &Delta) -> Vec<RowKey> {
    let mut keys = Vec::new();
    let mut add = |key: RowKey| {
        if !keys.contains(&key) {
            keys.push(key);
        }
    };
    let layer = |scope: &[ScopeSegment]| RowKey::Scope(scope.to_vec());
    for (scope, _) in delta.scopes().rows() {
        add(RowKey::Scope(scope.clone()));
    }
    for (actor, change) in delta.actors().rows() {
        add(RowKey::Actor(actor.clone()));
        add(layer(&actor.scope));
        if let Change::Put(declaration) = change
            && ActorType::from_str(&declaration.actor_type).is_some_and(ActorType::is_container)
        {
            let mut opened = actor.scope.clone();
            opened.push(ScopeSegment::Child(actor.local.as_str().to_owned()));
            add(RowKey::Scope(opened));
        }
    }
    for (actor, _) in delta.generations().rows() {
        add(layer(&actor.scope));
    }
    for (owner, _) in delta.presentations().rows() {
        add(RowKey::Presentation(owner.clone()));
        add(layer(owner.scope()));
    }
    for (edge, _) in delta.edges().rows() {
        add(RowKey::Edge(edge.clone()));
        add(layer(&edge.from.0.scope));
    }
    for (mount, _) in delta.exports().rows() {
        add(RowKey::Export(mount.clone()));
        add(layer(&mount.scope));
    }
    for (annotation, _) in delta.annotations().rows() {
        add(RowKey::Annotation(annotation.clone()));
        add(layer(&annotation.scope));
    }
    for (name, _) in delta.templates().rows() {
        add(RowKey::Template(name.clone()));
    }
    keys
}

pub(super) fn materialize_reached(
    delta: &Delta,
    scope: &[ScopeSegment],
    mut materialize: impl FnMut(&RowKey) -> Result<bool, FoldRejection>,
) -> Result<Vec<Value>, FoldRejection> {
    let keys: Vec<_> = reach(delta)
        .into_iter()
        .filter(|key| key.within(scope))
        .collect();
    let mut gone = Vec::new();
    for key in &keys {
        if materialize(key)? {
            continue;
        }
        let (_, owner) = key.retired_by();
        if !gone.contains(&owner) {
            if matches!(key, RowKey::Presentation(_)) && !keys.contains(&owner) {
                materialize(&owner)?;
            }
            gone.push(owner);
        }
    }
    gone.iter().map(RowKey::retire).collect()
}
