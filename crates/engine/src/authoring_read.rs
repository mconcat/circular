//! Read projections shared by daemon queries and the edit actor; no live world handles.
use crate::authoring_assembly::admission::{AUTHORING_EDIT_ADMISSION_QUERY, edit_admission_page};
use crate::{
    actor_catalog, authoring_assembly::ledger::AuthoringState, execution_profile::AuthoringBindings,
};
use circular_core::Value;
use circular_protocol::authoring_snapshot::{
    current_revision_value, environment_value, scope_identity_value,
};
use circular_protocol::declaration_payload::{
    PlanActorKey, QueryPage, QueryResult, Rejected, ScopeSegment, Terminal, decode_scope_identity,
};
use circular_protocol::{Partition, rejection_code::RejectionReason};

pub(crate) fn extract_declaration_revision(
    value: Value,
) -> Result<(Value, Option<circular_core::RevisionEpochId>), String> {
    let Value::Object(object) = value else {
        return Ok((value, None));
    };
    let mut fields = object.into_map();
    let revision = match fields.remove("declaration_revision") {
        Some(Value::UInt(revision)) if revision > 0 => {
            Some(circular_core::RevisionEpochId::new(revision))
        }
        Some(_) => return Err("declaration_revision must be a nonzero UInt".to_owned()),
        None => None,
    };
    Ok((
        Value::Object(circular_core::ObjectValue::from_map(fields)),
        revision,
    ))
}

pub(crate) fn authoring_snapshot_scope(
    value: Value,
) -> Result<Vec<circular_protocol::declaration_payload::ScopeSegment>, String> {
    let Value::Object(object) = value else {
        return Err("authoring-snapshot args must be an object containing scope".to_owned());
    };
    let mut fields = object.into_map();
    let scope = fields
        .remove("scope")
        .ok_or_else(|| "authoring-snapshot args.scope is required".to_owned())?;
    if let Some((unexpected, _)) = fields.into_iter().next() {
        return Err(format!(
            "unknown field {unexpected:?} in authoring-snapshot args"
        ));
    }
    decode_scope_identity(scope).map_err(|error| format!("invalid snapshot scope: {error}"))
}

pub(crate) fn authoring_snapshot_anchor(
    snapshot: &crate::authoring_assembly::ledger::AuthoringSnapshot,
    project: [u8; 32],
) -> Result<Value, String> {
    let cursor = i64::try_from(snapshot.cursor)
        .map_err(|_| "authoring snapshot cursor is too large for Int".to_owned())?;
    Value::object([
        (
            "authoring_revision",
            current_revision_value(snapshot.authoring_revision.as_deref()),
        ),
        ("cursor", Value::Int(cursor)),
        ("environment", environment_value(&snapshot.environment)?),
        ("project", Value::Bytes(project.to_vec())),
        ("scope", scope_identity_value(&snapshot.scope)),
        (
            "topology_revision",
            current_revision_value(snapshot.topology_revision.as_deref()),
        ),
    ])
    .map_err(|error| format!("authoring snapshot anchor: {error:?}"))
}
fn reject(reason: RejectionReason) -> Rejected {
    reason.reject(Partition::Query, reason.message())
}
fn complete(anchor: Value, items: Vec<Value>) -> QueryPage {
    QueryPage {
        anchor,
        items,
        terminal: Terminal::Complete,
        reached: None,
        cut: None,
        folded_from: None,
    }
}
/// The root page also carries each stored template's port rows or its fold rejection.
pub(crate) fn actor_ports(args: Value, authoring: &AuthoringState) -> Result<QueryPage, Rejected> {
    let result = (|| {
        let scope = authoring_snapshot_scope(args)?;
        let snapshot = authoring
            .snapshot(scope.clone())
            .map_err(|error| error.to_string())?;
        let current = authoring.current();
        let facts = current
            .actor_ports(&scope)
            .map_err(|error| error.to_string())?;
        let mut items = actor_catalog::authoring_port_items(facts)?;
        if scope.is_empty() {
            items.extend(actor_catalog::authoring_template_port_items(current)?);
        }
        Ok::<_, String>(complete(
            current_revision_value(snapshot.authoring_revision.as_deref()),
            items,
        ))
    })();
    result.map_err(|message| RejectionReason::Malformed.reject(Partition::Query, message))
}
pub(crate) fn catalog(bindings: &AuthoringBindings) -> Result<QueryPage, Rejected> {
    actor_catalog::catalog_items(&bindings.harnesses)
        .map(|items| complete(actor_catalog::catalog_anchor(), items))
        .map_err(|message| RejectionReason::Unresolved.reject(Partition::Query, message))
}
/// A member hand reads the same complete page as the session, within its own scope.
pub(crate) fn read(
    name: &str,
    args: Value,
    scope: &circular_plan::ScopeId,
    authoring: &AuthoringState,
    view: &circular_store::JournalView,
    bindings: &AuthoringBindings,
) -> Result<Value, Rejected> {
    let check = |field: &str,
                 wire: &[ScopeSegment],
                 actor: Option<&PlanActorKey>|
     -> Result<(), Rejected> {
        let asked = circular_plan::ScopeId::from_segments(
            wire.iter()
                .map(circular_runtime::product_identity::scope_segment_from_wire)
                .collect::<Vec<_>>(),
        )
        .map_err(|_| reject(RejectionReason::Malformed))?;
        if !scope.is_ancestor_of(&asked) {
            let key = actor.map(|key| format!(" `{key}`")).unwrap_or_default();
            return Err(Rejected {
                at: Some(Value::string(field)),
                ..RejectionReason::RoleInsufficient.reject(Partition::Query, format!(
                    "{name} requested {field}{key} in {}, outside the access granted for {} and its descendants",
                    asked.spelled(), scope.spelled()
                ))
            });
        }
        Ok(())
    };
    let page = match name {
        "authoring-snapshot" | "authoring.actor-ports" => {
            let (args, revision) = extract_declaration_revision(args)
                .map_err(|message| RejectionReason::Malformed.reject(Partition::Query, message))?;
            let requested = authoring_snapshot_scope(args.clone())
                .map_err(|message| RejectionReason::Malformed.reject(Partition::Query, message))?;
            check("scope", &requested, None)?;
            let historical = revision
                .map(|revision| crate::kernel::edit::authoring_at(view, revision))
                .transpose()
                .map_err(|message| RejectionReason::Unresolved.reject(Partition::Query, message))?;
            let authoring = historical.as_ref().unwrap_or(authoring);
            if name == "authoring.actor-ports" {
                actor_ports(args, authoring)?
            } else {
                let snapshot = authoring
                    .snapshot(requested)
                    .map_err(|_| reject(RejectionReason::Unresolved))?;
                let anchor = authoring_snapshot_anchor(&snapshot, authoring.creation().project)
                    .map_err(|_| reject(RejectionReason::Unresolved))?;
                complete(anchor, snapshot.items)
            }
        }
        AUTHORING_EDIT_ADMISSION_QUERY => {
            if let Some(value) = args.as_object().and_then(|object| object.get("scope"))
                && let Ok(requested) = decode_scope_identity(value.clone())
            {
                check("scope", &requested, None)?;
            }
            edit_admission_page(args, authoring, bindings)?
        }
        "actor.catalog" => {
            if args != Value::Null {
                return Err(reject(RejectionReason::Malformed));
            }
            catalog(bindings)?
        }
        "actor.create-admission" | "actor.configure-admission" => {
            if let Some(object) = args.as_object() {
                if let Some(value) = object.get("scope") {
                    let scope = decode_scope_identity(value.clone())
                        .map_err(|_| reject(RejectionReason::Malformed))?;
                    check("scope", &scope, None)?;
                }
                for field in ["actor", "authored_actor"] {
                    if let Some(value) = object.get(field).filter(|value| **value != Value::Null) {
                        let actor = circular_protocol::boundary_port::decode_boundary_actor_key(
                            value.clone(),
                        )
                        .map_err(|_| reject(RejectionReason::Malformed))?;
                        check(field, &actor.scope, Some(&actor))?;
                    }
                }
            }
            if name == "actor.create-admission" {
                actor_catalog::create_admission_page(args, authoring, bindings)?
            } else {
                actor_catalog::configuration_admission_page(args, authoring, bindings)?
            }
        }
        _ => return Err(reject(RejectionReason::Unresolved)),
    };
    Ok(QueryResult::Page(page).to_value())
}
