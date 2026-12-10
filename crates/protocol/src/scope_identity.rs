
use std::error::Error;
use std::fmt;

use circular_core::Value;

use crate::boundary_port::SynthBoundaryLocal;
use crate::wire_value::{
    PayloadRejection, args_arm, arm, decode_arm, exhausted, object_fields, take, text_of,
};

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ScopeSegment {
    Child(String),
    Instance { of: String, key: InstanceKey },
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum InstanceKey {
    Scalar(ScalarKey),
    Tuple(Vec<ScalarKey>),
}

impl InstanceKey {
    #[must_use]
    pub fn to_value(&self) -> Value {
        match self {
            Self::Scalar(value) => value.to_value(),
            Self::Tuple(values) => Value::Array(values.iter().map(ScalarKey::to_value).collect()),
        }
    }
}

impl From<ScalarKey> for InstanceKey {
    fn from(value: ScalarKey) -> Self {
        Self::Scalar(value)
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ScalarKey {
    Text(String),
    Int(i64),
    Bool(bool),
}

impl ScalarKey {
    #[must_use]
    pub fn to_value(&self) -> Value {
        match self {
            Self::Text(text) => Value::String(text.clone()),
            Self::Int(number) => Value::Int(*number),
            Self::Bool(flag) => Value::Bool(*flag),
        }
    }
}

impl ScopeSegment {
    #[must_use]
    pub fn to_value(&self) -> Value {
        match self {
            Self::Child(name) => arm(1, Value::String(name.clone())),
            Self::Instance { of, key } => args_arm(2, [Value::String(of.clone()), key.to_value()]),
        }
    }
}

#[must_use]
pub fn scope_identity_value(segments: &[ScopeSegment]) -> Value {
    Value::Array(segments.iter().map(ScopeSegment::to_value).collect())
}

#[must_use]
pub fn plan_actor_key_value(actor: &PlanActorKey) -> Value {
    Value::object([
        ("local", Value::String(actor.local.as_str().to_owned())),
        ("scope", scope_identity_value(&actor.scope)),
    ])
    .expect("plan actor key fields are unique")
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AddressRef<I> {
    Absolute(I),
    Relative(I),
}

impl<I> AddressRef<I> {
    /// The inverse of the shared address-arm decoder; the identity owns its value.
    pub fn to_value_with(&self, identity: impl FnOnce(&I) -> Value) -> Value {
        match self {
            Self::Absolute(value) => arm(1, identity(value)),
            Self::Relative(value) => arm(3, identity(value)),
        }
    }
}

pub type ScopeAddress = AddressRef<Vec<ScopeSegment>>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AddressContext {
    Mutation,
    AcceptedHistory,
    AuthoringSnapshot,
}

impl AddressContext {
    #[must_use]
    pub const fn admits<I>(self, address: &AddressRef<I>) -> bool {
        matches!(
            (self, address),
            (
                Self::Mutation | Self::AcceptedHistory,
                AddressRef::Absolute(_)
            ) | (Self::AuthoringSnapshot, AddressRef::Relative(_))
        )
    }
}

fn decode_scalar_key(value: Value) -> Result<ScalarKey, PayloadRejection> {
    match value {
        Value::String(text) => Ok(ScalarKey::Text(text)),
        Value::Int(number) => Ok(ScalarKey::Int(number)),
        Value::Bool(flag) => Ok(ScalarKey::Bool(flag)),
        _ => Err(PayloadRejection::WrongCarrier {
            key: "instance_key",
        }),
    }
}

pub fn decode_instance_key(value: Value) -> Result<InstanceKey, PayloadRejection> {
    match value {
        Value::Array(values) => values
            .into_iter()
            .map(decode_scalar_key)
            .collect::<Result<Vec<_>, _>>()
            .map(InstanceKey::Tuple),
        scalar => decode_scalar_key(scalar).map(InstanceKey::Scalar),
    }
}

fn decode_segment(value: Value) -> Result<ScopeSegment, PayloadRejection> {
    let (tag, mut arguments) = decode_arm(value, "segment")?;
    match tag {
        1 if arguments.len() == 1 => Ok(ScopeSegment::Child(text_of(
            arguments.pop().expect("one argument"),
            "segment",
        )?)),
        2 if arguments.len() == 2 => {
            let key = decode_instance_key(arguments.pop().expect("second argument"))?;
            let of = text_of(arguments.pop().expect("first argument"), "segment")?;
            Ok(ScopeSegment::Instance { of, key })
        }
        1 | 2 => Err(PayloadRejection::WrongCarrier { key: "segment" }),
        other => Err(PayloadRejection::UnknownArm { tag: other }),
    }
}

pub fn decode_scope_identity(value: Value) -> Result<Vec<ScopeSegment>, PayloadRejection> {
    let Value::Array(segments) = value else {
        return Err(PayloadRejection::WrongCarrier { key: "scope" });
    };
    segments.into_iter().map(decode_segment).collect()
}

pub(crate) fn decode_address<I>(
    value: Value,
    identity: impl FnOnce(Value) -> Result<I, PayloadRejection>,
) -> Result<AddressRef<I>, PayloadRejection> {
    let Value::Array(mut parts) = value else {
        return Err(PayloadRejection::WrongCarrier { key: "address" });
    };
    if parts.len() != 2 {
        return Err(PayloadRejection::WrongCarrier { key: "address" });
    }
    let identity = identity(parts.remove(1))?;
    let Value::Int(tag) = parts.remove(0) else {
        return Err(PayloadRejection::WrongCarrier { key: "address" });
    };
    match tag {
        1 => Ok(AddressRef::Absolute(identity)),
        3 => Ok(AddressRef::Relative(identity)),
        other => Err(PayloadRejection::UnknownArm { tag: other }),
    }
}

pub fn decode_scope_address(value: Value) -> Result<ScopeAddress, PayloadRejection> {
    decode_address(value, decode_scope_identity)
}

#[derive(Clone, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct AuthoredLocal(String);

impl fmt::Debug for AuthoredLocal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, formatter)
    }
}

impl AuthoredLocal {
    pub fn try_new(spelling: impl Into<String>) -> Result<Self, ReservedLocalSpelling> {
        let spelling = spelling.into();
        if is_reserved_local_spelling(&spelling) {
            return Err(ReservedLocalSpelling);
        }
        Ok(Self(spelling))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReservedLocalSpelling;

impl fmt::Display for ReservedLocalSpelling {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("authored actor local uses the reserved `_bn` spelling")
    }
}

impl Error for ReservedLocalSpelling {}

#[derive(Clone, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ActorLocal {
    Authored(AuthoredLocal),
    Synth(SynthBoundaryLocal),
}

impl fmt::Debug for ActorLocal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), formatter)
    }
}

impl ActorLocal {
    #[must_use]
    pub fn parse(spelling: impl Into<String>) -> Self {
        let spelling = spelling.into();
        if is_reserved_local_spelling(&spelling) {
            Self::Synth(SynthBoundaryLocal::from_wire_spelling(spelling))
        } else {
            Self::Authored(
                AuthoredLocal::try_new(spelling)
                    .expect("non-reserved spelling is always an authored local"),
            )
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Authored(local) => local.as_str(),
            Self::Synth(local) => local.as_str(),
        }
    }
}

impl From<AuthoredLocal> for ActorLocal {
    fn from(local: AuthoredLocal) -> Self {
        Self::Authored(local)
    }
}

impl From<SynthBoundaryLocal> for ActorLocal {
    fn from(local: SynthBoundaryLocal) -> Self {
        Self::Synth(local)
    }
}

impl fmt::Display for ActorLocal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl PartialEq<str> for ActorLocal {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for ActorLocal {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

pub(crate) fn is_reserved_local_spelling(local: &str) -> bool {
    local.starts_with("_bn")
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct PlanActorKey {
    pub scope: Vec<ScopeSegment>,
    pub local: ActorLocal,
}

impl fmt::Display for PlanActorKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(
            &circular_core::spelling::actor(&self.scope, &self.local),
            formatter,
        )
    }
}

impl circular_core::spelling::SpelledSegment for ScopeSegment {
    fn spelled(&self) -> circular_core::spelling::SegmentText<'_> {
        use circular_core::spelling::{ScalarText, SegmentText};
        fn scalar(value: &ScalarKey) -> ScalarText<'_> {
            match value {
                ScalarKey::Text(text) => ScalarText::Text(text),
                ScalarKey::Int(number) => ScalarText::Int(*number),
                ScalarKey::Bool(flag) => ScalarText::Bool(*flag),
            }
        }
        match self {
            Self::Child(name) => SegmentText::Child(name),
            Self::Instance { of, key } => SegmentText::Instance {
                of,
                key: match key {
                    InstanceKey::Scalar(value) => vec![scalar(value)],
                    InstanceKey::Tuple(values) => values.iter().map(scalar).collect(),
                },
            },
        }
    }
}

#[must_use]
pub fn spelled_scope(
    scope: &[ScopeSegment],
) -> circular_core::spelling::ScopeText<'_, ScopeSegment> {
    circular_core::spelling::ScopeText(scope)
}

pub fn decode_plan_actor_key(value: Value) -> Result<PlanActorKey, PayloadRejection> {
    let mut fields = object_fields(value, "actor")?;
    let spelling = text_of(take(&mut fields, "local")?, "local")?;
    let scope = decode_scope_identity(take(&mut fields, "scope")?)?;
    exhausted(fields)?;
    Ok(PlanActorKey {
        scope,
        local: ActorLocal::parse(spelling),
    })
}

pub fn decode_actor_address(value: Value) -> Result<AddressRef<PlanActorKey>, PayloadRejection> {
    decode_address(value, decode_plan_actor_key)
}

#[cfg(test)]
mod actor_local_tests {
    use super::*;

    fn actor_value(local: &str) -> Value {
        Value::object([
            ("local", Value::String(local.to_owned())),
            ("scope", Value::Array(Vec::new())),
        ])
        .expect("two unique keys")
    }

    #[test]
    fn authored_local_rejects_reserved_synth_spellings() {
        assert_eq!(
            AuthoredLocal::try_new("_bni1_0123456789abcdef0123456789"),
            Err(ReservedLocalSpelling)
        );
        assert_eq!(
            AuthoredLocal::try_new("_bno1_0123456789abcdef0123456789"),
            Err(ReservedLocalSpelling)
        );
        assert_eq!(
            AuthoredLocal::try_new("worker").map(|local| local.as_str().to_owned()),
            Ok("worker".to_owned())
        );
    }

    #[test]
    fn decoder_recovers_both_local_arms_without_changing_the_wire_spelling() {
        let authored = decode_plan_actor_key(actor_value("worker")).expect("authored key decodes");
        assert!(matches!(&authored.local, ActorLocal::Authored(_)));
        assert_eq!(authored.local.as_str(), "worker");
        let authored_wire = crate::boundary_port::encode_boundary_actor_key(&authored)
            .expect("authored key encodes");
        assert_eq!(
            crate::boundary_port::decode_boundary_actor_key(authored_wire),
            Ok(authored)
        );

        let spelling = "_bni1_0123456789abcdef0123456789";
        let synth = decode_plan_actor_key(actor_value(spelling)).expect("synth key decodes");
        assert!(matches!(&synth.local, ActorLocal::Synth(_)));
        assert_eq!(synth.local.as_str(), spelling);
        let synth_wire =
            crate::boundary_port::encode_boundary_actor_key(&synth).expect("synth key encodes");
        assert_eq!(
            crate::boundary_port::decode_boundary_actor_key(synth_wire),
            Ok(synth)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use circular_core::{Boundary, Ceilings, encode};

    const CEILINGS: Ceilings = Ceilings::for_boundary(Boundary::Wire);

    fn segments(names: &[&str]) -> Value {
        Value::Array(
            names
                .iter()
                .map(|name| Value::Array(vec![Value::Int(1), Value::String((*name).to_owned())]))
                .collect(),
        )
    }

    #[test]
    fn generated_scope_identities_round_trip_canonically() {
        for seed in 0_u64..64 {
            let identity = (0..seed % 8)
                .map(|i| {
                    let n = seed.wrapping_mul(0x9e3779b97f4a7c15).rotate_left(i as u32);
                    let kind = (seed / 8 + i) % 4;
                    if kind == 0 {
                        return ScopeSegment::Child(format!("child{n}"));
                    }
                    ScopeSegment::Instance {
                        of: format!("worker{i}"),
                        key: InstanceKey::Scalar(match kind {
                            1 => ScalarKey::Int(n as i64),
                            2 => ScalarKey::Text(format!("Ω{n}")),
                            _ => ScalarKey::Bool(n & 8 == 0),
                        }),
                    }
                })
                .collect::<Vec<_>>();
            let context = format!("seed={seed} input={identity:?}");
            let value = scope_identity_value(&identity);
            let bytes = encode(&value, CEILINGS).expect(&context);
            let decoded = decode_scope_identity(value).expect(&context);
            assert_eq!(decoded, identity, "{context}");
            assert_eq!(
                encode(&scope_identity_value(&decoded), CEILINGS),
                Ok(bytes),
                "{context}"
            );
        }
    }

    #[test]
    fn the_two_address_arms_open_by_their_tags() {
        let one = vec![ScopeSegment::Child("a".to_owned())];
        for (tag, expected) in [
            (1, AddressRef::Absolute(one.clone())),
            (3, AddressRef::Relative(one.clone())),
        ] {
            assert_eq!(
                decode_scope_address(arm(tag, &["a"])).expect("opens"),
                expected
            );
        }
    }

    fn arm(tag: i64, names: &[&str]) -> Value {
        Value::Array(vec![Value::Int(tag), segments(names)])
    }

    #[test]
    fn a_nested_scope_keeps_its_segments() {
        let decoded = decode_scope_address(arm(1, &["outer", "inner"])).expect("opens");
        assert_eq!(
            decoded,
            AddressRef::Absolute(vec![
                ScopeSegment::Child("outer".to_owned()),
                ScopeSegment::Child("inner".to_owned()),
            ])
        );
    }

    #[test]
    fn segment_order_is_the_hierarchy() {
        let forward = decode_scope_address(arm(1, &["a", "b"])).expect("opens");
        let backward = decode_scope_address(arm(1, &["b", "a"])).expect("opens");
        assert_ne!(forward, backward, "sorting merges the two scopes into one");
    }

    #[test]
    fn a_segment_name_must_be_text() {
        let value = Value::Array(vec![
            Value::Int(1),
            Value::Array(vec![Value::Array(vec![
                Value::Int(1),
                Value::bytes(b"a".to_vec()),
            ])]),
        ]);
        assert_eq!(
            decode_scope_address(value),
            Err(PayloadRejection::WrongCarrier { key: "segment" })
        );
    }

    #[test]
    fn an_instance_segment_carries_a_scalar_key() {
        let value = Value::Array(vec![
            Value::Int(1),
            Value::Array(vec![Value::Array(vec![
                Value::Int(2),
                Value::String("grid".to_owned()),
                Value::Int(7),
            ])]),
        ]);
        assert_eq!(
            decode_scope_address(value).expect("opens"),
            AddressRef::Absolute(vec![ScopeSegment::Instance {
                of: "grid".to_owned(),
                key: InstanceKey::Scalar(ScalarKey::Int(7)),
            }])
        );
    }

    #[test]
    fn each_context_admits_its_arm() {
        let arms = [(1, "absolute"), (3, "relative")];
        let expected = [
            (AddressContext::Mutation, [true, false]),
            (AddressContext::AcceptedHistory, [true, false]),
            (AddressContext::AuthoringSnapshot, [false, true]),
        ];
        for (context, admits) in expected {
            for ((tag, name), admitted) in arms.iter().zip(admits) {
                let address = decode_scope_address(arm(*tag, &["a"])).expect("opens");
                assert_eq!(
                    context.admits(&address),
                    admitted,
                    "{context:?} {} {name}",
                    if admitted {
                        "must accept"
                    } else {
                        "must refuse"
                    }
                );
            }
        }
    }
}
