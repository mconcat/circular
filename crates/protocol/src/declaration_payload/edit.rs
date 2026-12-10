
use circular_core::{Ceilings, Value};

use crate::declaration_payload::environment::{AuthoringEnvironment, decode_environment};
use crate::scope_identity::{ScopeSegment, decode_scope_identity};
use crate::wire_value::{
    PayloadRejection, bytes_of, decode_arm, exhausted, object, optional, take,
};
use crate::{DeclarationVerb, StableVerb, verb_from_tag};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ExpectedRevision {
    Absent,
    At(Vec<u8>),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EditCommand {
    pub verb: DeclarationVerb,
    pub body: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Edit {
    pub commit_id: Vec<u8>,
    pub scope: Vec<ScopeSegment>,
    pub expected_revision: Option<ExpectedRevision>,
    pub expected_environment: AuthoringEnvironment,
    pub commands: Vec<Value>,
}

pub fn decode_expected_revision(value: Value) -> Result<ExpectedRevision, PayloadRejection> {
    let (tag, mut arguments) = decode_arm(value, "expected_revision")?;
    let revision = match arguments.len() {
        0 => None,
        1 => Some(bytes_of(
            arguments.pop().expect("one argument"),
            "expected_revision",
        )?),
        _ => {
            return Err(PayloadRejection::WrongCarrier {
                key: "expected_revision",
            });
        }
    };
    match (tag, revision) {
        (1, None) => Ok(ExpectedRevision::Absent),
        (2, Some(revision)) => Ok(ExpectedRevision::At(revision)),
        (other, _) => Err(PayloadRejection::UnknownArm { tag: other }),
    }
}

pub fn decode_edit_command(value: Value) -> Result<EditCommand, PayloadRejection> {
    let Value::Array(pair) = value else {
        return Err(PayloadRejection::WrongCarrier { key: "commands" });
    };
    let [Value::Int(tag), Value::Bytes(body)] = <[Value; 2]>::try_from(pair)
        .map_err(|_| PayloadRejection::WrongCarrier { key: "commands" })?
    else {
        return Err(PayloadRejection::WrongCarrier { key: "commands" });
    };
    let verb = u8::try_from(tag)
        .ok()
        .and_then(verb_from_tag)
        .and_then(|verb| match verb {
            StableVerb::Declaration(verb) if verb.is_content() => Some(verb),
            _ => None,
        })
        .ok_or(PayloadRejection::UnknownArm { tag })?;
    Ok(EditCommand { verb, body })
}

pub fn decode_edit(bytes: &[u8], ceilings: Ceilings) -> Result<Edit, PayloadRejection> {
    let mut fields = object(bytes, ceilings)?;
    let Value::Array(commands) = take(&mut fields, "commands")? else {
        return Err(PayloadRejection::WrongCarrier { key: "commands" });
    };
    let commit_id = bytes_of(take(&mut fields, "commit_id")?, "commit_id")?;
    let expected_environment = decode_environment(take(&mut fields, "expected_environment")?)?;
    let expected_revision = optional(&mut fields, "expected_revision")
        .map(decode_expected_revision)
        .transpose()?;
    let scope = decode_scope_identity(take(&mut fields, "scope")?)?;
    exhausted(fields)?;
    Ok(Edit {
        commit_id,
        scope,
        expected_revision,
        expected_environment,
        commands,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use circular_core::Boundary;
    use circular_core::{ObjectValue, encode};

    const CEILINGS: Ceilings = Ceilings::for_boundary(Boundary::Wire);

    fn environment() -> Value {
        Value::Object(
            ObjectValue::try_from_entries([
                ("declaration_schema".to_owned(), Value::bytes(vec![1])),
                ("spec_set".to_owned(), Value::bytes(vec![3])),
            ])
            .expect("two axes"),
        )
    }

    fn segments(names: &[&str]) -> Value {
        Value::Array(
            names
                .iter()
                .map(|name| Value::Array(vec![Value::Int(1), Value::String((*name).to_owned())]))
                .collect(),
        )
    }

    fn set_flags_command() -> Value {
        Value::Array(vec![Value::Int(19), Value::bytes(vec![0xf1, 0xf2])])
    }

    fn edit_body(entries: Vec<(&str, Value)>) -> Vec<u8> {
        let object = ObjectValue::try_from_entries(
            entries
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value)),
        )
        .expect("keys do not overlap");
        encode(&Value::Object(object), CEILINGS).expect("encodes")
    }

    fn full_body(revision: Option<Value>) -> Vec<u8> {
        let mut entries = vec![
            ("commands", Value::Array(vec![set_flags_command()])),
            ("commit_id", Value::bytes(vec![1, 2, 3, 4])),
            ("expected_environment", environment()),
            ("scope", segments(&["outer", "inner"])),
        ];
        if let Some(revision) = revision {
            entries.push(("expected_revision", revision));
        }
        edit_body(entries)
    }

    #[test]
    fn an_edit_opens_with_the_published_spelling() {
        let decoded = decode_edit(&full_body(Some(Value::Int(1))), CEILINGS).expect("decodes");
        assert_eq!(decoded.commit_id, vec![1, 2, 3, 4]);
        assert_eq!(
            decoded.scope,
            vec![
                ScopeSegment::Child("outer".to_owned()),
                ScopeSegment::Child("inner".to_owned()),
            ]
        );
        assert_eq!(decoded.expected_revision, Some(ExpectedRevision::Absent));
        assert_eq!(decoded.expected_environment.declaration_schema, vec![1]);
        assert_eq!(decoded.expected_environment.spec_set, vec![3]);
        assert_eq!(decoded.commands, vec![set_flags_command()]);
        assert_eq!(
            decode_edit_command(decoded.commands[0].clone()),
            Ok(EditCommand {
                verb: DeclarationVerb::SetFlags,
                body: vec![0xf1, 0xf2],
            })
        );
    }

    #[test]
    fn a_missing_expected_revision_is_no_precondition_and_absent_is_a_value() {
        let without = decode_edit(&full_body(None), CEILINGS).expect("no precondition");
        assert_eq!(without.expected_revision, None);
        let absent = decode_edit(&full_body(Some(Value::Int(1))), CEILINGS).expect("Absent");
        assert_eq!(absent.expected_revision, Some(ExpectedRevision::Absent));
        let at = Value::Array(vec![Value::Int(2), Value::bytes(vec![0xab; 32])]);
        let at = decode_edit(&full_body(Some(at)), CEILINGS).expect("At");
        assert_eq!(
            at.expected_revision,
            Some(ExpectedRevision::At(vec![0xab; 32]))
        );
        assert_eq!(
            decode_edit(&full_body(Some(Value::Int(3))), CEILINGS),
            Err(PayloadRejection::UnknownArm { tag: 3 })
        );
    }

    #[test]
    fn the_environment_is_a_required_product_of_two_axes() {
        let partial = Value::Object(
            ObjectValue::try_from_entries([(
                "declaration_schema".to_owned(),
                Value::bytes(vec![1]),
            )])
            .expect("one axis"),
        );
        let bytes = edit_body(vec![
            ("commands", Value::Array(Vec::new())),
            ("commit_id", Value::bytes(vec![1])),
            ("expected_environment", partial),
            ("scope", segments(&[])),
        ]);
        assert_eq!(
            decode_edit(&bytes, CEILINGS),
            Err(PayloadRejection::MissingKey("spec_set"))
        );
        let bytes = edit_body(vec![
            ("commands", Value::Array(Vec::new())),
            ("commit_id", Value::bytes(vec![1])),
            ("scope", segments(&[])),
        ]);
        assert_eq!(
            decode_edit(&bytes, CEILINGS),
            Err(PayloadRejection::MissingKey("expected_environment"))
        );
    }

    #[test]
    fn the_scope_is_a_segment_sequence_without_an_address_arm() {
        let armed = Value::Array(vec![Value::Int(1), segments(&["a"])]);
        let bytes = edit_body(vec![
            ("commands", Value::Array(Vec::new())),
            ("commit_id", Value::bytes(vec![1])),
            ("expected_environment", environment()),
            ("scope", armed),
        ]);
        assert!(decode_edit(&bytes, CEILINGS).is_err());
    }

    #[test]
    fn a_command_tag_outside_the_content_verbs_is_refused() {
        for tag in [87, 21, 22, 4, 0, 300] {
            let item = Value::Array(vec![Value::Int(tag), Value::bytes(vec![0])]);
            let bytes = edit_body(vec![
                ("commands", Value::Array(vec![item.clone()])),
                ("commit_id", Value::bytes(vec![1])),
                ("expected_environment", environment()),
                ("scope", segments(&[])),
            ]);
            assert_eq!(
                decode_edit(&bytes, CEILINGS).map(|edit| edit.commands),
                Ok(vec![item.clone()]),
                "tag {tag}"
            );
            assert_eq!(
                decode_edit_command(item),
                Err(PayloadRejection::UnknownArm { tag }),
                "tag {tag}"
            );
        }
        for tag in [8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 80, 83, 84] {
            let command =
                decode_edit_command(Value::Array(vec![Value::Int(tag), Value::bytes(vec![0])]))
                    .expect("a content verb tag opens");
            assert!(command.verb.is_content(), "tag {tag}");
        }
    }

    #[test]
    fn a_command_is_exactly_a_tag_and_body_pair() {
        for value in [
            Value::Array(vec![Value::Int(19)]),
            Value::Array(vec![Value::Int(19), Value::bytes(vec![0]), Value::Null]),
            Value::Array(vec![Value::Int(19), Value::String("x".to_owned())]),
            Value::Int(19),
        ] {
            assert_eq!(
                decode_edit_command(value.clone()),
                Err(PayloadRejection::WrongCarrier { key: "commands" }),
                "{value:?}"
            );
        }
    }

    #[test]
    fn an_unknown_key_is_refused_rather_than_dropped() {
        for unknown in ["surprise", "epoch"] {
            let bytes = edit_body(vec![
                ("commands", Value::Array(Vec::new())),
                ("commit_id", Value::bytes(vec![1])),
                ("expected_environment", environment()),
                ("scope", segments(&[])),
                (unknown, Value::Int(1)),
            ]);
            assert_eq!(
                decode_edit(&bytes, CEILINGS),
                Err(PayloadRejection::UnknownKey(unknown.to_owned()))
            );
        }
    }

    #[test]
    fn a_missing_key_is_refused_rather_than_defaulted() {
        let bytes = edit_body(vec![
            ("commit_id", Value::bytes(vec![1])),
            ("expected_environment", environment()),
            ("scope", segments(&[])),
        ]);
        assert_eq!(
            decode_edit(&bytes, CEILINGS),
            Err(PayloadRejection::MissingKey("commands"))
        );
        let bytes = edit_body(vec![
            ("commands", Value::Array(Vec::new())),
            ("expected_environment", environment()),
            ("scope", segments(&[])),
        ]);
        assert_eq!(
            decode_edit(&bytes, CEILINGS),
            Err(PayloadRejection::MissingKey("commit_id"))
        );
    }

    #[test]
    fn a_wrong_carrier_is_refused() {
        let bytes = edit_body(vec![
            ("commands", Value::Array(Vec::new())),
            ("commit_id", Value::String("1234".to_owned())),
            ("expected_environment", environment()),
            ("scope", segments(&[])),
        ]);
        assert_eq!(
            decode_edit(&bytes, CEILINGS),
            Err(PayloadRejection::WrongCarrier { key: "commit_id" })
        );
        let bytes = edit_body(vec![
            ("commands", Value::bytes(vec![19])),
            ("commit_id", Value::bytes(vec![1])),
            ("expected_environment", environment()),
            ("scope", segments(&[])),
        ]);
        assert_eq!(
            decode_edit(&bytes, CEILINGS),
            Err(PayloadRejection::WrongCarrier { key: "commands" })
        );
    }

    #[test]
    fn bytes_that_are_not_a_value_are_refused() {
        assert!(matches!(
            decode_edit(&[0xff, 0xff], CEILINGS),
            Err(PayloadRejection::Codec(_))
        ));
    }
}
