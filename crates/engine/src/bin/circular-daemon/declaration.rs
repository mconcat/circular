use crate::daemon::session::{COMMAND_RESULT, answer_with};
#[cfg(test)]
use circular_core::Value;
use circular_protocol::EnvelopeHeader;
use circular_protocol::Partition;
#[cfg(test)]
use circular_protocol::declaration_payload;
use circular_protocol::declaration_payload::CommandResult;
use circular_protocol::rejection_code::RejectionReason;
#[cfg(test)]
use engine::authoring_assembly::ledger as authoring;
#[cfg(test)]
use engine::execution_profile::ProductExecutionProfile;

pub(crate) fn answer_declaration(
    stream: &mut impl circular_transport::LocalByteStream<Error = std::io::Error>,
    header: EnvelopeHeader,
    result: CommandResult,
) -> Result<(), circular_transport::SessionIoError> {
    answer_with(stream, header, COMMAND_RESULT, result)
}

pub(crate) fn malformed(detail: String) -> CommandResult {
    CommandResult::Rejected(RejectionReason::Malformed.reject(Partition::Declaration, detail))
}

#[cfg(test)]
mod tests {
    use circular_core::{Boundary, Ceilings, Value, decode, encode};
    use circular_protocol::authoring_snapshot::AuthoringSnapshotEncoder;
    use circular_protocol::declaration_payload::{
        ActorDeclaration, ActorFlags, ActorLocal, AddressRef, AnnotationDeclaration,
        AnnotationKind, AuthoredLocal, CommandResult, MoveToScope, PayloadRejection, PlanActorKey,
        PlanAnnotationKey, ScopeSegment,
    };
    use circular_protocol::{DeclarationVerb, Partition};
    use engine::authoring_assembly::admission::apply_content;
    use engine::authoring_assembly::fold::EditCandidate;
    use engine::authoring_assembly::ledger::JournalEntryRejection;
    use engine::authoring_assembly::rejection::{FoldRejection, PersistedFault};
    use engine::authoring_assembly::verb::{ContentVerb, accepted_item};

    fn edit_assembly_rejected(error: FoldRejection) -> CommandResult {
        CommandResult::Rejected(engine::authoring_assembly::admission::edit_rejection(
            None,
            engine::authoring_assembly::admission::assembly_rejection(
                error,
                Partition::Declaration,
            ),
        ))
    }

    fn actor(scope: Vec<ScopeSegment>, local: &str) -> PlanActorKey {
        PlanActorKey {
            scope,
            local: AuthoredLocal::try_new(local)
                .expect("test actor local is authored")
                .into(),
        }
    }

    #[test]
    fn annotation_mutations_round_trip_through_daemon_accepted_history_canonicalization() {
        let actor = actor(vec![ScopeSegment::Child("stage".to_owned())], "source");
        let annotation = PlanAnnotationKey {
            scope: actor.scope.clone(),
            local: "note".to_owned(),
        };
        let declaration = AnnotationDeclaration {
            kind: AnnotationKind::Note,
            refs: vec![actor.clone()],
            body: "check this".to_owned(),
        };
        let Value::Object(snapshot) = AuthoringSnapshotEncoder::new(&[])
            .upsert_annotation(&annotation, &declaration)
            .expect("snapshot command encodes")
        else {
            panic!("snapshot command object")
        };
        let mut mutation = snapshot.into_map();
        mutation.remove("kind");
        let Value::Array(address) = mutation.get_mut("annotation").expect("address") else {
            panic!("annotation address array")
        };
        address[0] = Value::Int(1);
        let upsert_body = encode(
            &Value::object(mutation).expect("upsert body"),
            Ceilings::for_boundary(Boundary::Wire),
        )
        .expect("upsert body encodes");

        let accepted =
            accepted_item(DeclarationVerb::UpsertAnnotation, &upsert_body).expect("canonicalizes");
        let fields = accepted.as_object().expect("accepted command object");
        assert_eq!(fields.get("kind"), Some(&Value::string("UpsertAnnotation")));
        assert_eq!(
            fields
                .get("annotation")
                .and_then(Value::as_array)
                .map(|arm| &arm[0]),
            Some(&Value::Int(1)),
            "the accepted item keeps the absolute arm"
        );
        assert_eq!(
            ContentVerb::from_accepted(&accepted).expect("accepted history reopens"),
            ContentVerb::UpsertAnnotation {
                annotation: annotation.clone(),
                declaration,
            }
        );

        let Value::Object(upsert_value) =
            decode(&upsert_body, Ceilings::for_boundary(Boundary::Wire))
                .expect("mutation upsert decodes")
        else {
            panic!("mutation upsert object")
        };
        let retire_body = Value::object([(
            "annotation",
            upsert_value.get("annotation").expect("identity").clone(),
        )])
        .expect("retire body");
        let retire_body =
            encode(&retire_body, Ceilings::for_boundary(Boundary::Wire)).expect("retire encodes");
        let accepted =
            accepted_item(DeclarationVerb::RetireAnnotation, &retire_body).expect("canonicalizes");
        assert_eq!(
            accepted.as_object().and_then(|fields| fields.get("kind")),
            Some(&Value::string("RetireAnnotation"))
        );
        assert_eq!(
            ContentVerb::from_accepted(&accepted).expect("accepted history reopens"),
            ContentVerb::RetireAnnotation { annotation }
        );
    }

    #[test]
    fn reserved_synth_local_is_rejected_only_on_the_authored_upsert_path() {
        let declaration = ActorDeclaration {
            config_refs: Vec::new(),
            actor_type: "tap".to_owned(),
            config: Value::Null,
        };
        let local = circular_protocol::boundary_port::SynthBoundaryLocal::derive(
            circular_protocol::boundary_port::BoundaryPortDirection::Inlet,
            "source",
            &circular_plan::PortId::try_new("out").expect("test port"),
        )
        .expect("synth local derives");
        let synth = PlanActorKey {
            scope: Vec::new(),
            local: ActorLocal::Synth(local),
        };
        let Value::Object(snapshot) = AuthoringSnapshotEncoder::new(&[])
            .upsert_actor(&synth, &declaration)
            .expect("snapshot command encodes")
        else {
            panic!("snapshot command object")
        };
        let mut mutation = snapshot.into_map();
        mutation.remove("kind");
        let Value::Array(address) = mutation.get_mut("actor").expect("actor address") else {
            panic!("actor address array")
        };
        address[0] = Value::Int(1);
        let body = encode(
            &Value::object(mutation).expect("upsert body"),
            Ceilings::for_boundary(Boundary::Wire),
        )
        .expect("upsert body encodes");
        let item = accepted_item(DeclarationVerb::UpsertActor, &body).expect("item canonicalizes");
        assert!(matches!(
            ContentVerb::from_accepted(&item),
            Err(JournalEntryRejection::Corrupt(FoldRejection::Persisted(
                PersistedFault::CommandDecode {
                    error: PayloadRejection::ReservedLocalSpelling,
                    ..
                }
            )))
        ));
        let mut candidate = EditCandidate::open(Vec::new()).expect("root candidate opens");
        assert!(matches!(
            apply_content(
                DeclarationVerb::UpsertActor,
                &body,
                &mut candidate,
                Partition::Declaration
            ),
            Err(_)
        ));
        assert!(candidate.tables().actors().rows().is_empty());
    }

    #[test]
    fn move_to_scope_accepted_history_keeps_every_address_absolute() {
        let command = MoveToScope {
            actors: vec![AddressRef::Absolute(actor(Vec::new(), "moving"))],
            target: AddressRef::Absolute(vec![ScopeSegment::Child("group".to_owned())]),
        };
        let body = command
            .encode(Ceilings::for_boundary(Boundary::Wire))
            .expect("encodes");
        let accepted = accepted_item(DeclarationVerb::MoveToScope, &body).expect("canonicalizes");
        let fields = accepted.as_object().expect("accepted command object");
        assert_eq!(fields.get("kind"), Some(&Value::string("MoveToScope")));
        let arm = |address: &Value| address.as_array().map(|parts| parts[0].clone());
        assert_eq!(fields.get("target").and_then(arm), Some(Value::Int(1)));
        assert_eq!(
            fields
                .get("actors")
                .and_then(Value::as_array)
                .map(|actors| actors.iter().filter_map(arm).collect::<Vec<_>>()),
            Some(vec![Value::Int(1)])
        );
        assert_eq!(
            ContentVerb::from_accepted(&accepted).expect("absolute accepted command decodes"),
            ContentVerb::MoveToScope {
                actors: vec![actor(Vec::new(), "moving")],
                target: vec![ScopeSegment::Child("group".to_owned())],
            }
        );
    }
}

#[cfg(test)]
mod template_tests {
    use super::*;
    use circular_protocol::DeclarationVerb;
    use engine::authoring_assembly::admission::apply_content;
    use engine::authoring_assembly::fold as assembly;

    #[test]
    fn template_content_applies_at_the_root_and_retains_the_command_value() {
        use circular_core::{Boundary, Ceilings};
        let body = Value::object([
            ("name", Value::string("worker")),
            ("commands", Value::array([])),
        ])
        .unwrap();
        let bytes = circular_core::encode(&body, Ceilings::for_boundary(Boundary::Wire)).unwrap();
        let mut candidate = assembly::EditCandidate::open(vec![]).unwrap();
        let (item, _) = apply_content(
            DeclarationVerb::UpsertTemplate,
            &bytes,
            &mut candidate,
            Partition::Declaration,
        )
        .expect("the root accepts a template");
        assert_eq!(candidate.assemble().unwrap().templates().len(), 1);
        assert_eq!(
            item,
            Value::object([
                ("name", Value::string("worker")),
                ("commands", Value::array([])),
                ("kind", Value::string("UpsertTemplate"))
            ])
            .unwrap()
        );
        let mut child =
            assembly::EditCandidate::open(vec![declaration_payload::ScopeSegment::Child(
                "child".into(),
            )])
            .unwrap();
        assert!(matches!(
            apply_content(
                DeclarationVerb::UpsertTemplate,
                &bytes,
                &mut child,
                Partition::Declaration
            ),
            Err(_)
        ));
        let bytes = circular_core::encode(
            &Value::object([("name", Value::string("worker"))]).unwrap(),
            Ceilings::for_boundary(Boundary::Wire),
        )
        .unwrap();
        let (item, _) = apply_content(
            DeclarationVerb::RetireTemplate,
            &bytes,
            &mut candidate,
            Partition::Declaration,
        )
        .expect("the root retires the template");
        assert!(candidate.assemble().unwrap().templates().is_empty());
        assert_eq!(
            item,
            Value::object([
                ("kind", Value::string("RetireTemplate")),
                ("name", Value::string("worker"))
            ])
            .unwrap()
        );
    }
}
