
use circular_core::{Boundary, Ceilings, Value, decode};
use circular_protocol::DeclarationVerb;
use circular_protocol::declaration_payload::PresentationOwner;
use circular_protocol::declaration_payload::{
    self as wire, ActorDeclaration, ActorFlags, AddressContext, AddressRef, AnnotationDeclaration,
    AuthoringEnvironment, DeclaredEdgeKey, EdgeDeclaration, ExportDeclaration, PayloadRejection,
    PlanActorKey, PlanAnnotationKey, PlanExportKey, PresentationPatch, ScopeDeclaration,
    ScopeSegment,
};

use circular_protocol::authoring_snapshot::CompactedDeclarationRejection;

use super::ledger::JournalEntryRejection;
use super::rejection::{JournalVocabulary, PersistedFault};

circular_core::closed_table! {
    pub enum ContentKind {
        UpsertActor => "UpsertActor",
        RetireActor => "RetireActor",
        UpsertEdge => "UpsertEdge",
        RetireEdge => "RetireEdge",
        UpsertScope => "UpsertScope",
        RetireScope => "RetireScope",
        MoveToScope => "MoveToScope",
        UpsertExportMount => "UpsertExportMount",
        RetireExportMount => "RetireExportMount",
        UpsertAnnotation => "UpsertAnnotation",
        RetireAnnotation => "RetireAnnotation",
        SetPresentation => "SetPresentation",
        SetFlags => "SetFlags",
        UpsertTemplate => "UpsertTemplate",
        RetireTemplate => "RetireTemplate",
        ReplaceAuthoringEnvironment => "ReplaceAuthoringEnvironment",
    }
}

impl ContentKind {
    #[must_use]
    pub const fn of(verb: DeclarationVerb) -> Option<Self> {
        use DeclarationVerb as V;
        Some(match verb {
            V::UpsertActor => Self::UpsertActor,
            V::RetireActor => Self::RetireActor,
            V::UpsertEdge => Self::UpsertEdge,
            V::RetireEdge => Self::RetireEdge,
            V::UpsertScope => Self::UpsertScope,
            V::RetireScope => Self::RetireScope,
            V::MoveToScope => Self::MoveToScope,
            V::UpsertExportMount => Self::UpsertExportMount,
            V::RetireExportMount => Self::RetireExportMount,
            V::UpsertAnnotation => Self::UpsertAnnotation,
            V::RetireAnnotation => Self::RetireAnnotation,
            V::SetPresentation => Self::SetPresentation,
            V::SetFlags => Self::SetFlags,
            V::UpsertTemplate => Self::UpsertTemplate,
            V::RetireTemplate => Self::RetireTemplate,
            V::Edit | V::CommandResult => return None,
        })
    }
}

pub fn accepted_item(verb: DeclarationVerb, payload: &[u8]) -> Result<Value, PayloadRejection> {
    let kind = ContentKind::of(verb).ok_or(PayloadRejection::ArmNotAdmitted)?;
    let Value::Object(object) =
        decode(payload, Ceilings::for_boundary(Boundary::Wire)).map_err(PayloadRejection::Codec)?
    else {
        return Err(PayloadRejection::NotAnObject);
    };
    let mut fields = object.into_map();
    if fields
        .insert("kind".to_owned(), Value::String(kind.as_str().to_owned()))
        .is_some()
    {
        return Err(PayloadRejection::UnknownKey("kind".to_owned()));
    }
    Ok(Value::Object(fields.into()))
}

pub(crate) fn edit_contents(commands: &[Value]) -> Vec<(usize, ContentVerb)> {
    commands
        .iter()
        .enumerate()
        .filter_map(|(index, command)| {
            let command = wire::decode_edit_command(command.clone()).ok()?;
            let item = accepted_item(command.verb, &command.body).ok()?;
            ContentVerb::from_accepted(&item)
                .ok()
                .map(|content| (index, content))
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub enum ContentVerb {
    UpsertActor {
        actor: PlanActorKey,
        declaration: ActorDeclaration,
    },
    RetireActor {
        actor: PlanActorKey,
    },
    UpsertEdge {
        declaration: EdgeDeclaration,
    },
    RetireEdge {
        edge: DeclaredEdgeKey,
    },
    UpsertScope {
        scope: Vec<ScopeSegment>,
        declaration: ScopeDeclaration,
    },
    RetireScope {
        scope: Vec<ScopeSegment>,
    },
    MoveToScope {
        actors: Vec<PlanActorKey>,
        target: Vec<ScopeSegment>,
    },
    UpsertExportMount {
        mount: PlanExportKey,
        declaration: ExportDeclaration,
    },
    RetireExportMount {
        mount: PlanExportKey,
    },
    UpsertAnnotation {
        annotation: PlanAnnotationKey,
        declaration: AnnotationDeclaration,
    },
    RetireAnnotation {
        annotation: PlanAnnotationKey,
    },
    SetPresentation {
        owner: PresentationOwner,
        presentation: PresentationPatch<PlanActorKey>,
    },
    SetFlags {
        actor: PlanActorKey,
        flags: ActorFlags,
    },
    UpsertTemplate {
        name: String,
        commands: Vec<Value>,
    },
    RetireTemplate {
        name: String,
    },
    ReplaceAuthoringEnvironment {
        replacement: AuthoringEnvironment,
    },
}

impl ContentVerb {
    pub(crate) fn authoring_scopes(&self) -> Vec<&[ScopeSegment]> {
        match self {
            Self::UpsertActor { actor, .. }
            | Self::RetireActor { actor }
            | Self::SetFlags { actor, .. } => vec![&actor.scope],
            Self::UpsertEdge { declaration } => {
                vec![&declaration.from.0.scope, &declaration.to.0.scope]
            }
            Self::RetireEdge { edge } => vec![&edge.from.0.scope, &edge.to.0.scope],
            Self::UpsertScope { scope, .. } | Self::RetireScope { scope } => vec![scope],
            Self::MoveToScope { actors, target } => actors
                .iter()
                .map(|actor| actor.scope.as_slice())
                .chain(std::iter::once(target.as_slice()))
                .collect(),
            Self::UpsertExportMount { mount, .. } | Self::RetireExportMount { mount } => {
                vec![&mount.scope]
            }
            Self::UpsertAnnotation { annotation, .. } | Self::RetireAnnotation { annotation } => {
                vec![&annotation.scope]
            }
            Self::SetPresentation { owner, .. } => vec![owner.scope()],
            Self::UpsertTemplate { .. }
            | Self::RetireTemplate { .. }
            | Self::ReplaceAuthoringEnvironment { .. } => vec![&[]],
        }
    }

    pub fn from_accepted(item: &Value) -> Result<Self, JournalEntryRejection> {
        let Value::Object(object) = item else {
            return Err(PersistedFault::CommandNotObject.into());
        };
        let mut fields = object.clone().into_map();
        let Some(Value::String(spelling)) = fields.remove("kind") else {
            return Err(PersistedFault::CommandWithoutKind.into());
        };
        let Some(kind) = ContentKind::from_str(&spelling) else {
            return Err(JournalEntryRejection::UnknownVocabulary(
                JournalVocabulary::CommandKind(spelling),
            ));
        };
        let body = Value::Object(fields.into());
        let corrupt = |error| PersistedFault::CommandDecode {
            kind: spelling.clone(),
            error,
        };
        let history = AddressContext::AcceptedHistory;
        Ok(match kind {
            ContentKind::UpsertActor => {
                let command = wire::upsert_actor_from_value(body, history).map_err(corrupt)?;
                Self::UpsertActor {
                    actor: identity(command.actor),
                    declaration: command.declaration,
                }
            }
            ContentKind::RetireActor => Self::RetireActor {
                actor: identity(
                    wire::retire_actor_from_value(body, history)
                        .map_err(corrupt)?
                        .actor,
                ),
            },
            ContentKind::UpsertEdge => Self::UpsertEdge {
                declaration: wire::upsert_edge_from_value(body, history)
                    .map_err(corrupt)?
                    .declaration,
            },
            ContentKind::RetireEdge => Self::RetireEdge {
                edge: identity(
                    wire::retire_edge_from_value(body, history)
                        .map_err(corrupt)?
                        .edge,
                ),
            },
            ContentKind::UpsertScope => {
                let command = wire::upsert_scope_from_value(body, history).map_err(corrupt)?;
                Self::UpsertScope {
                    scope: identity(command.scope),
                    declaration: command.declaration,
                }
            }
            ContentKind::RetireScope => Self::RetireScope {
                scope: identity(
                    wire::retire_scope_from_value(body, history)
                        .map_err(corrupt)?
                        .scope,
                ),
            },
            ContentKind::MoveToScope => {
                let command = wire::move_to_scope_from_value(body, history).map_err(corrupt)?;
                Self::MoveToScope {
                    actors: command.actors.into_iter().map(identity).collect(),
                    target: identity(command.target),
                }
            }
            ContentKind::UpsertExportMount => {
                let command =
                    wire::upsert_export_mount_from_value(body, history).map_err(corrupt)?;
                Self::UpsertExportMount {
                    mount: identity(command.mount),
                    declaration: command.declaration,
                }
            }
            ContentKind::RetireExportMount => Self::RetireExportMount {
                mount: identity(
                    wire::retire_export_mount_from_value(body, history)
                        .map_err(corrupt)?
                        .mount,
                ),
            },
            ContentKind::UpsertAnnotation => {
                let command = wire::upsert_annotation_from_value(body, history).map_err(corrupt)?;
                Self::UpsertAnnotation {
                    annotation: identity(command.annotation),
                    declaration: command.declaration,
                }
            }
            ContentKind::RetireAnnotation => Self::RetireAnnotation {
                annotation: identity(
                    wire::retire_annotation_from_value(body, history)
                        .map_err(corrupt)?
                        .annotation,
                ),
            },
            ContentKind::SetPresentation => {
                let command = wire::set_presentation_from_value(body, history).map_err(corrupt)?;
                Self::SetPresentation {
                    owner: command.owner.map(identity, identity),
                    presentation: command.presentation,
                }
            }
            ContentKind::SetFlags => {
                let command = wire::set_flags_from_value(body, history).map_err(corrupt)?;
                Self::SetFlags {
                    actor: identity(command.actor),
                    flags: command.flags,
                }
            }
            ContentKind::UpsertTemplate => {
                let command = wire::upsert_template_from_value(body).map_err(corrupt)?;
                Self::UpsertTemplate {
                    name: command.name,
                    commands: command.commands,
                }
            }
            ContentKind::RetireTemplate => Self::RetireTemplate {
                name: wire::retire_template_from_value(body)
                    .map_err(corrupt)?
                    .name,
            },
            ContentKind::ReplaceAuthoringEnvironment => Self::ReplaceAuthoringEnvironment {
                replacement: wire::replace_authoring_environment_from_value(body)
                    .map_err(corrupt)?
                    .replacement,
            },
        })
    }
}

impl ContentVerb {
    pub fn from_snapshot_item(item: &Value) -> Result<Self, CompactedDeclarationRejection> {
        let Value::Object(object) = item else {
            return Err(PayloadRejection::NotAnObject.into());
        };
        let mut fields = object.clone().into_map();
        let spelling = match fields.remove("kind") {
            Some(Value::String(spelling)) => spelling,
            Some(_) => return Err(PayloadRejection::WrongCarrier { key: "kind" }.into()),
            None => return Err(PayloadRejection::MissingKey("kind").into()),
        };
        let Some(kind) = ContentKind::from_str(&spelling) else {
            return Err(CompactedDeclarationRejection::UnknownKind(spelling));
        };
        let body = Value::Object(fields.into());
        let snapshot = AddressContext::AuthoringSnapshot;
        Ok(match kind {
            ContentKind::UpsertTemplate => {
                let command = wire::upsert_template_from_value(body)?;
                Self::UpsertTemplate {
                    name: command.name,
                    commands: command.commands,
                }
            }
            ContentKind::UpsertScope => {
                let command = wire::upsert_scope_from_value(body, snapshot)?;
                Self::UpsertScope {
                    scope: identity(command.scope),
                    declaration: command.declaration,
                }
            }
            ContentKind::UpsertActor => {
                let command = wire::upsert_actor_from_value(body, snapshot)?;
                Self::UpsertActor {
                    actor: identity(command.actor),
                    declaration: command.declaration,
                }
            }
            ContentKind::UpsertEdge => Self::UpsertEdge {
                declaration: wire::upsert_edge_from_value(body, snapshot)?.declaration,
            },
            ContentKind::UpsertExportMount => {
                let command = wire::upsert_export_mount_from_value(body, snapshot)?;
                Self::UpsertExportMount {
                    mount: identity(command.mount),
                    declaration: command.declaration,
                }
            }
            ContentKind::UpsertAnnotation => {
                let command = wire::upsert_annotation_from_value(body, snapshot)?;
                Self::UpsertAnnotation {
                    annotation: identity(command.annotation),
                    declaration: command.declaration,
                }
            }
            ContentKind::SetFlags => {
                let command = wire::set_flags_from_value(body, snapshot)?;
                Self::SetFlags {
                    actor: identity(command.actor),
                    flags: command.flags,
                }
            }
            ContentKind::SetPresentation => {
                let command = wire::set_presentation_from_value(body, snapshot)?;
                Self::SetPresentation {
                    owner: command.owner.map(identity, identity),
                    presentation: command.presentation,
                }
            }
            ContentKind::RetireActor
            | ContentKind::RetireEdge
            | ContentKind::RetireScope
            | ContentKind::MoveToScope
            | ContentKind::RetireExportMount
            | ContentKind::RetireAnnotation
            | ContentKind::RetireTemplate
            | ContentKind::ReplaceAuthoringEnvironment => {
                return Err(CompactedDeclarationRejection::UnknownKind(spelling));
            }
        })
    }
}

fn identity<I>(address: AddressRef<I>) -> I {
    match address {
        AddressRef::Absolute(identity) | AddressRef::Relative(identity) => identity,
    }
}
