
use circular_core::{Ceilings, CodecError, Value, decode, encode};

use crate::scope_identity::{
    AddressContext, AddressRef, PlanActorKey, ScopeAddress, decode_actor_address,
    decode_scope_address, plan_actor_key_value, scope_identity_value,
};
#[cfg(test)]
use crate::scope_identity::{InstanceKey, ScalarKey, ScopeSegment};
use crate::wire_value::{
    PayloadRejection, decode_arm, exhausted, object_fields, object_from_value, take,
};

circular_core::closed_table! {
    pub enum ScopeRole: i64 {
        Concrete = 1,
        Template = 2,
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScopeDeclaration {
    pub role: ScopeRole,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UpsertScope {
    pub scope: ScopeAddress,
    pub declaration: ScopeDeclaration,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RetireScope {
    pub scope: ScopeAddress,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MoveToScope {
    pub actors: Vec<AddressRef<PlanActorKey>>,
    pub target: ScopeAddress,
}

fn decode_scope_role(value: Value) -> Result<ScopeRole, PayloadRejection> {
    let (tag, arguments) = decode_arm(value, "role")?;
    if !arguments.is_empty() {
        return Err(PayloadRejection::WrongCarrier { key: "role" });
    }
    ScopeRole::from_tag(tag).ok_or(PayloadRejection::UnknownArm { tag })
}

fn decode_scope_declaration(value: Value) -> Result<ScopeDeclaration, PayloadRejection> {
    let mut fields = object_fields(value, "declaration")?;
    let role = decode_scope_role(take(&mut fields, "role")?)?;
    exhausted(fields)?;
    Ok(ScopeDeclaration { role })
}

pub fn decode_upsert_scope(
    bytes: &[u8],
    context: AddressContext,
    ceilings: Ceilings,
) -> Result<UpsertScope, PayloadRejection> {
    upsert_scope_from_value(
        decode(bytes, ceilings).map_err(PayloadRejection::Codec)?,
        context,
    )
}

pub fn upsert_scope_from_value(
    value: Value,
    context: AddressContext,
) -> Result<UpsertScope, PayloadRejection> {
    let mut fields = object_from_value(value)?;
    let declaration = decode_scope_declaration(take(&mut fields, "declaration")?)?;
    let scope = decode_scope_address(take(&mut fields, "scope")?)?;
    exhausted(fields)?;

    if !context.admits(&scope) {
        return Err(PayloadRejection::ArmNotAdmitted);
    }

    Ok(UpsertScope { scope, declaration })
}

pub fn retire_scope_from_value(
    value: Value,
    context: AddressContext,
) -> Result<RetireScope, PayloadRejection> {
    let mut fields = object_from_value(value)?;
    let scope = decode_scope_address(take(&mut fields, "scope")?)?;
    exhausted(fields)?;

    if !context.admits(&scope) {
        return Err(PayloadRejection::ArmNotAdmitted);
    }

    Ok(RetireScope { scope })
}

fn actor_address_value(actor: &AddressRef<PlanActorKey>) -> Value {
    actor.to_value_with(plan_actor_key_value)
}

fn scope_address_value(scope: &ScopeAddress) -> Value {
    scope.to_value_with(|segments| scope_identity_value(segments))
}

impl MoveToScope {
    #[must_use]
    pub fn to_value(&self) -> Value {
        Value::object([
            (
                "actors",
                Value::Array(self.actors.iter().map(actor_address_value).collect()),
            ),
            ("target", scope_address_value(&self.target)),
        ])
        .expect("move-to-scope fields are unique")
    }

    pub fn encode(&self, ceilings: Ceilings) -> Result<Vec<u8>, CodecError> {
        encode(&self.to_value(), ceilings)
    }
}

pub fn decode_move_to_scope(
    bytes: &[u8],
    context: AddressContext,
    ceilings: Ceilings,
) -> Result<MoveToScope, PayloadRejection> {
    move_to_scope_from_value(
        decode(bytes, ceilings).map_err(PayloadRejection::Codec)?,
        context,
    )
}

pub fn move_to_scope_from_value(
    value: Value,
    context: AddressContext,
) -> Result<MoveToScope, PayloadRejection> {
    let mut fields = object_from_value(value)?;
    let Value::Array(actor_values) = take(&mut fields, "actors")? else {
        return Err(PayloadRejection::WrongCarrier { key: "actors" });
    };
    let actors = actor_values
        .into_iter()
        .map(decode_actor_address)
        .collect::<Result<Vec<_>, _>>()?;
    let target = decode_scope_address(take(&mut fields, "target")?)?;
    exhausted(fields)?;

    if !context.admits(&target) || actors.iter().any(|actor| !context.admits(actor)) {
        return Err(PayloadRejection::ArmNotAdmitted);
    }

    Ok(MoveToScope { actors, target })
}

pub fn decode_retire_scope(
    bytes: &[u8],
    context: AddressContext,
    ceilings: Ceilings,
) -> Result<RetireScope, PayloadRejection> {
    retire_scope_from_value(
        decode(bytes, ceilings).map_err(PayloadRejection::Codec)?,
        context,
    )
}

#[cfg(test)]
mod scope_tests {
    use super::*;
    use circular_core::{ObjectValue, encode};

    const CEILINGS: Ceilings = Ceilings::for_boundary(circular_core::Boundary::Wire);

    fn declaration(role: i64) -> Value {
        Value::Object(
            ObjectValue::try_from_entries([("role".to_owned(), Value::Int(role))])
                .expect("one key"),
        )
    }

    fn upsert_body(scope: Value, declaration_value: Value) -> Vec<u8> {
        let object = ObjectValue::try_from_entries([
            ("declaration".to_owned(), declaration_value),
            ("scope".to_owned(), scope),
        ])
        .expect("two keys");
        encode(&Value::Object(object), CEILINGS).expect("encodes")
    }

    fn retire_body(scope: Value) -> Vec<u8> {
        let object = ObjectValue::try_from_entries([("scope".to_owned(), scope)]).expect("one key");
        encode(&Value::Object(object), CEILINGS).expect("encodes")
    }

    fn address(tag: i64, names: &[&str]) -> Value {
        Value::Array(vec![
            Value::Int(tag),
            Value::Array(
                names
                    .iter()
                    .map(|name| {
                        Value::Array(vec![Value::Int(1), Value::String((*name).to_owned())])
                    })
                    .collect(),
            ),
        ])
    }

    #[test]
    fn an_instance_tailed_address_is_admitted() {
        let scope = Value::Array(vec![
            Value::Int(1),
            Value::Array(vec![
                Value::Array(vec![Value::Int(1), Value::String("fleet".to_owned())]),
                Value::Array(vec![
                    Value::Int(2),
                    Value::String("session-cell".to_owned()),
                    Value::String("s-1".to_owned()),
                ]),
            ]),
        ]);
        let bytes = upsert_body(scope, declaration(1));
        let decoded =
            decode_upsert_scope(&bytes, AddressContext::Mutation, CEILINGS).expect("decodes");

        let AddressRef::Absolute(segments) = &decoded.scope else {
            panic!("it is an absolute address");
        };
        assert_eq!(
            segments[1],
            ScopeSegment::Instance {
                of: "session-cell".to_owned(),
                key: InstanceKey::Scalar(ScalarKey::Text("s-1".to_owned())),
            }
        );
    }

    #[test]
    fn an_unassigned_role_tag_is_rejected() {
        assert_eq!(
            decode_upsert_scope(
                &upsert_body(address(1, &["cell"]), declaration(3)),
                AddressContext::Mutation,
                CEILINGS
            ),
            Err(PayloadRejection::UnknownArm { tag: 3 })
        );
    }

    fn declaration_with_role(role: Value) -> Value {
        Value::Object(ObjectValue::try_from_entries([("role".to_owned(), role)]).expect("one key"))
    }

    #[test]
    fn a_retire_carries_only_its_target() {
        let decoded = decode_retire_scope(
            &retire_body(address(1, &["fleet", "cell"])),
            AddressContext::Mutation,
            CEILINGS,
        )
        .expect("decodes");
        assert_eq!(
            decoded.scope,
            AddressRef::Absolute(vec![
                ScopeSegment::Child("fleet".to_owned()),
                ScopeSegment::Child("cell".to_owned()),
            ])
        );

        let with_declaration = upsert_body(address(1, &["fleet", "cell"]), declaration(1));
        assert_eq!(
            decode_retire_scope(&with_declaration, AddressContext::Mutation, CEILINGS),
            Err(PayloadRejection::UnknownKey("declaration".to_owned()))
        );
    }

    #[test]
    fn the_context_admits_its_arm_and_arm_two_is_vacant() {
        let relative = upsert_body(address(3, &["draft"]), declaration(1));
        assert_eq!(
            decode_upsert_scope(&relative, AddressContext::Mutation, CEILINGS),
            Err(PayloadRejection::ArmNotAdmitted)
        );
        assert!(
            decode_upsert_scope(&relative, AddressContext::AuthoringSnapshot, CEILINGS).is_ok()
        );
        for context in [
            AddressContext::Mutation,
            AddressContext::AcceptedHistory,
            AddressContext::AuthoringSnapshot,
        ] {
            assert_eq!(
                decode_upsert_scope(
                    &upsert_body(address(2, &["draft"]), declaration(1)),
                    context,
                    CEILINGS
                ),
                Err(PayloadRejection::UnknownArm { tag: 2 }),
                "{context:?}"
            );
            assert_eq!(
                decode_retire_scope(&retire_body(address(2, &["draft"])), context, CEILINGS),
                Err(PayloadRejection::UnknownArm { tag: 2 }),
                "{context:?}"
            );
        }
    }
    fn scope(tag: i64, names: &[&str]) -> ScopeAddress {
        let segments = names
            .iter()
            .map(|name| ScopeSegment::Child((*name).to_owned()))
            .collect();
        match tag {
            1 => AddressRef::Absolute(segments),
            3 => AddressRef::Relative(segments),
            _ => panic!("test address tag is assigned"),
        }
    }

    fn actor(tag: i64, scope: &[&str], local: &str) -> AddressRef<PlanActorKey> {
        let key = PlanActorKey {
            scope: scope
                .iter()
                .map(|name| ScopeSegment::Child((*name).to_owned()))
                .collect(),
            local: crate::scope_identity::AuthoredLocal::try_new(local)
                .expect("test actor local is authored")
                .into(),
        };
        match tag {
            1 => AddressRef::Absolute(key),
            3 => AddressRef::Relative(key),
            _ => panic!("test address tag is assigned"),
        }
    }

    #[test]
    fn generated_move_to_scope_commands_round_trip_canonically() {
        for seed in 0..64 {
            let command = MoveToScope {
                actors: (0..seed % 6)
                    .map(|i| actor(1, &[&format!("fleet{seed}")], &format!("actor{i}")))
                    .collect(),
                target: scope(1, &[&format!("folded{seed}")]),
            };
            let context = format!("seed={seed} input={command:?}");
            let bytes = command.encode(CEILINGS).expect(&context);
            let decoded =
                decode_move_to_scope(&bytes, AddressContext::Mutation, CEILINGS).expect(&context);
            assert_eq!(decoded, command, "{context}");
            assert_eq!(decoded.encode(CEILINGS), Ok(bytes), "{context}");
        }
    }

    #[test]
    fn an_empty_move_set_is_well_formed_and_decoded() {
        let command = MoveToScope {
            actors: Vec::new(),
            target: scope(1, &["target"]),
        };
        assert_eq!(
            decode_move_to_scope(
                &command.encode(CEILINGS).expect("encodes"),
                AddressContext::Mutation,
                CEILINGS,
            ),
            Ok(command)
        );
    }

    #[test]
    fn target_and_every_actor_must_be_admitted_by_the_context() {
        let disallowed_target = MoveToScope {
            actors: vec![actor(1, &["root"], "one")],
            target: scope(3, &["draft"]),
        };
        assert_eq!(
            decode_move_to_scope(
                &disallowed_target.encode(CEILINGS).expect("encodes"),
                AddressContext::AcceptedHistory,
                CEILINGS,
            ),
            Err(PayloadRejection::ArmNotAdmitted)
        );

        let disallowed_second_actor = MoveToScope {
            actors: vec![actor(1, &["root"], "one"), actor(3, &["draft"], "two")],
            target: scope(1, &["target"]),
        };
        assert_eq!(
            decode_move_to_scope(
                &disallowed_second_actor.encode(CEILINGS).expect("encodes"),
                AddressContext::AcceptedHistory,
                CEILINGS,
            ),
            Err(PayloadRejection::ArmNotAdmitted)
        );

        let snapshot = MoveToScope {
            actors: vec![actor(3, &["root"], "one"), actor(3, &["root"], "two")],
            target: scope(3, &["target"]),
        };
        assert!(
            decode_move_to_scope(
                &snapshot.encode(CEILINGS).expect("encodes"),
                AddressContext::AuthoringSnapshot,
                CEILINGS,
            )
            .is_ok()
        );
    }

    fn raw_entry(bytes: &mut Vec<u8>, key: &str, value: &Value) {
        bytes.extend_from_slice(&u32::try_from(key.len()).expect("short key").to_be_bytes());
        bytes.extend_from_slice(key.as_bytes());
        bytes.extend_from_slice(&encode(value, CEILINGS).expect("value encodes"));
    }

    #[test]
    fn target_before_actors_is_rejected_as_a_noncanonical_key_order() {
        let command = MoveToScope {
            actors: vec![actor(1, &["root"], "one")],
            target: scope(1, &["target"]),
        };
        let Value::Object(object) = command.to_value() else {
            panic!("command is an object");
        };
        let mut fields = object.into_map();
        let actors = fields.remove("actors").expect("actors field");
        let target = fields.remove("target").expect("target field");

        let mut bytes = vec![8];
        bytes.extend_from_slice(&2_u32.to_be_bytes());
        raw_entry(&mut bytes, "target", &target);
        raw_entry(&mut bytes, "actors", &actors);

        assert_eq!(
            decode_move_to_scope(&bytes, AddressContext::Mutation, CEILINGS),
            Err(PayloadRejection::Codec(CodecError::ObjectKeyOrder))
        );
    }
}
