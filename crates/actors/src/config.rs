
use std::collections::{BTreeMap, BTreeSet, btree_map::Entry as MapEntry};
use std::error::Error;
use std::fmt;

use circular_core::spelling::{self, Quoted};
use circular_core::{Fields, FloatValue, Millis, NonZeroMillis, NotObject};
use circular_core::{Value, ValueKind};
use circular_expr::{ConfigPath, EvalMode, Segment, ValuePath};
use circular_protocol::port_type::decode_port_flow;
use circular_runtime::{AgentHarnessName, AgentTerminalName, EmptyAgentName};

use crate::ports::PortId;
use crate::spec::{DisplayTextError, Label};
use crate::types::{BaseShape, GroundFlow, Name, Shape, flow_from_port_type, value_matches_shape};

#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct PayloadRoot;

impl PayloadRoot {
    #[must_use]
    pub fn path() -> PayloadPath {
        ValuePath::new(Self, [])
    }
}

pub type PayloadPath = ValuePath<PayloadRoot>;

pub fn payload_path_from_value(value: &Value) -> Result<PayloadPath, PayloadPathError> {
    let Some(segments) = value.as_array() else {
        return Err(PayloadPathError::NotAnArray { got: value.kind() });
    };

    let mut path = ValuePath::new(PayloadRoot, []);
    for (at, segment) in segments.iter().enumerate() {
        if let Some(key) = segment.as_str() {
            path = path.join_key(key);
        } else if let Some(index) = segment.as_int() {
            let index =
                u64::try_from(index).map_err(|_| PayloadPathError::NegativeIndex { at, index })?;
            path = path.join_index(index);
        } else {
            return Err(PayloadPathError::SegmentNotKeyOrIndex {
                at,
                got: segment.kind(),
            });
        }
    }
    Ok(path)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PayloadPathError {
    NotAnArray {
        got: ValueKind,
    },
    SegmentNotKeyOrIndex {
        at: usize,
        got: ValueKind,
    },
    NegativeIndex {
        at: usize,
        index: i64,
    },
}

impl fmt::Display for PayloadPathError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAnArray { got } => {
                write!(formatter, "exact payload path must be an array, got {got}")
            }
            Self::SegmentNotKeyOrIndex { at, got } => write!(
                formatter,
                "path segment {at} must be a string key or an integer index, got {got}"
            ),
            Self::NegativeIndex { at, index } => write!(
                formatter,
                "index {index} at path segment {at} must be nonnegative"
            ),
        }
    }
}

impl Error for PayloadPathError {}

circular_core::closed_table! {
    #[derive(Ord, PartialOrd)]
    pub enum IntervalDomain {
        Milliseconds => "milliseconds",
        NonZeroMilliseconds => "nonzero_milliseconds",
    }
}

circular_core::closed_table! {
    #[derive(Ord, PartialOrd)]
    pub enum IntegerMinimum: i64 {
        Zero = 0,
        One = 1,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IntegerBound(i64);

impl IntegerBound {
    pub const fn try_new(value: i64) -> Result<Self, IntegerBoundError> {
        if value < 0 {
            return Err(IntegerBoundError::Negative);
        }
        Ok(Self(value))
    }

    #[must_use]
    pub const fn get(self) -> i64 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IntegerBoundError {
    Negative,
}

impl fmt::Display for IntegerBoundError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::Negative => "integer bound must be nonnegative",
        };
        formatter.write_str(message)
    }
}

impl Error for IntegerBoundError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IntegerCount {
    minimum: IntegerMinimum,
    maximum: Option<IntegerBound>,
}

impl IntegerCount {
    pub fn try_new(
        minimum: IntegerMinimum,
        maximum: Option<IntegerBound>,
    ) -> Result<Self, IntegerCountError> {
        if let Some(maximum) = maximum
            && maximum.get() < minimum.tag()
        {
            return Err(IntegerCountError { minimum, maximum });
        }
        Ok(Self { minimum, maximum })
    }

    #[must_use]
    pub const fn minimum(&self) -> IntegerMinimum {
        self.minimum
    }

    #[must_use]
    pub const fn maximum(&self) -> Option<IntegerBound> {
        self.maximum
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IntegerCountError {
    minimum: IntegerMinimum,
    maximum: IntegerBound,
}

impl IntegerCountError {
    #[must_use]
    pub const fn minimum(&self) -> IntegerMinimum {
        self.minimum
    }

    #[must_use]
    pub const fn maximum(&self) -> IntegerBound {
        self.maximum
    }
}

impl fmt::Display for IntegerCountError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "integer-count maximum {} is below the minimum {}",
            self.maximum.get(),
            self.minimum.tag()
        )
    }
}

impl Error for IntegerCountError {}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClosedTags {
    members: BTreeSet<String>,
}

impl ClosedTags {
    pub fn try_from_members<I, S>(members: I) -> Result<Self, ClosedTagsError>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut canonical = BTreeSet::new();
        for member in members {
            let member = member.into();
            if !canonical.insert(member.clone()) {
                return Err(ClosedTagsError::DuplicateMember(member));
            }
        }
        if canonical.is_empty() {
            return Err(ClosedTagsError::Empty);
        }
        Ok(Self { members: canonical })
    }

    #[must_use]
    pub fn contains(&self, value: &str) -> bool {
        self.members.contains(value)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.members.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.members.is_empty()
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = &str> {
        self.members.iter().map(String::as_str)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClosedTagsError {
    Empty,
    DuplicateMember(String),
}

impl fmt::Display for ClosedTagsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => formatter.write_str("closed tags must not be empty"),
            Self::DuplicateMember(member) => {
                write!(formatter, "duplicate closed-tag member {member:?}")
            }
        }
    }
}

impl Error for ClosedTagsError {}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum TextDomain {
    Label,
    Name,
    AgentHarnessName,
    ToolName,
    ModelProviderName,
    ModelName,
    AgentTerminalName,
}

impl TextDomain {
    pub const ALL: [Self; 7] = [
        Self::Label,
        Self::Name,
        Self::AgentHarnessName,
        Self::ToolName,
        Self::ModelProviderName,
        Self::ModelName,
        Self::AgentTerminalName,
    ];

    /// Catalog CanonicalText spelling. Harness names are published as ClosedTags instead.
    #[must_use]
    pub const fn catalog_name(self) -> Option<&'static str> {
        match self {
            Self::Label => Some("label"),
            Self::Name => Some("name"),
            Self::AgentHarnessName | Self::AgentTerminalName => None,
            Self::ToolName => Some("tool_name"),
            Self::ModelProviderName => Some("model_provider_name"),
            Self::ModelName => Some("model_name"),
        }
    }

    #[must_use]
    pub const fn noun(self) -> &'static str {
        match self {
            Self::Label => "label",
            Self::Name => "name",
            Self::AgentHarnessName => "agent harness name",
            Self::AgentTerminalName => "agent terminal name",
            Self::ToolName => "tool name",
            Self::ModelProviderName => "model provider name",
            Self::ModelName => "model name",
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum TextParser {
    Label,
    AgentHarnessName,
    AgentTerminalName,
}

impl TextDomain {
    const fn parser(self) -> Result<TextParser, UnresolvedConfigConstraint> {
        match self {
            Self::Label => Ok(TextParser::Label),
            Self::AgentHarnessName => Ok(TextParser::AgentHarnessName),
            Self::AgentTerminalName => Ok(TextParser::AgentTerminalName),
            Self::Name => Err(UnresolvedConfigConstraint::NameParser),
            Self::ToolName => Err(UnresolvedConfigConstraint::ToolNameParser),
            Self::ModelProviderName => Err(UnresolvedConfigConstraint::ModelProviderNameParser),
            Self::ModelName => Err(UnresolvedConfigConstraint::ModelNameParser),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConfigConstraint {
    Interval(IntervalDomain),
    IntegerCount(IntegerCount),
    FiniteNumber,
    ClosedUnitInterval,
    ClosedTags(ClosedTags),
    CanonicalText(TextDomain),
    CanonicalTypeExpr,
    ExactPayloadPath,
    /// A canonical event stream whose item is in the existing BaseShape vocabulary.
    CanonicalBaseStream,
    IntervalList(IntervalDomain),
}

circular_core::closed_table! {
    /// Wire arms of the create-input ConfigConstraint projection.
    pub enum ConfigConstraintArm: i64 {
        Interval = 1,
        IntegerCount = 2,
        FiniteNumber = 3,
        ClosedUnitInterval = 4,
        ClosedTags = 5,
        CanonicalText = 6,
        CanonicalTypeExpr = 7,
        ExactPayloadPath = 8,
        CanonicalBaseStream = 9,
        IntervalList = 10,
        TextWithSuggestions = 11,
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConfigDecodeError {
    Unresolved(UnresolvedConfigConstraint),
    IntervalKind {
        actual: ValueKind,
    },
    IntervalListKind {
        actual: ValueKind,
    },
    NegativeInterval {
        actual: i64,
    },
    ZeroInterval,
    CountKind {
        actual: ValueKind,
    },
    CountBelowMinimum {
        actual: i64,
        minimum: i64,
    },
    CountAboveMaximum {
        actual: i64,
        maximum: i64,
    },
    FiniteKind {
        actual: ValueKind,
    },
    NonFinite {
        actual: FloatValue,
    },
    UnitIntervalKind {
        actual: ValueKind,
    },
    NonFiniteUnitInterval {
        actual: FloatValue,
    },
    OutsideUnitInterval {
        actual: FloatValue,
    },
    TagKind {
        actual: ValueKind,
    },
    UnknownTag {
        actual: String,
        allowed: Vec<String>,
    },
    StringKind {
        actual: ValueKind,
    },
    CanonicalTextKind {
        domain: TextDomain,
        actual: ValueKind,
    },
    InvalidLabel {
        actual: String,
        source: DisplayTextError,
    },
    InvalidAgentHarnessName(EmptyAgentName),
    InvalidAgentTerminalName(EmptyAgentName),
    InvalidTypeExpr(circular_protocol::port_type::PortTypeCodecError),
    NonGroundTypeExpr,
    PayloadPath(PayloadPathError),
}

impl fmt::Display for ConfigDecodeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unresolved(error) => error.fmt(formatter),
            Self::IntervalKind { actual } => {
                write!(formatter, "interval must be an integer, got {actual}")
            }
            Self::IntervalListKind { actual } => {
                write!(formatter, "interval list must be an array, got {actual}")
            }
            Self::NegativeInterval { actual } => {
                write!(formatter, "interval must be nonnegative, got {actual}")
            }
            Self::ZeroInterval => formatter.write_str("interval must be nonzero"),
            Self::CountKind { actual } => {
                write!(formatter, "count must be an integer, got {actual}")
            }
            Self::CountBelowMinimum { actual, minimum } => {
                write!(
                    formatter,
                    "count {actual} is below the minimum of {minimum}"
                )
            }
            Self::CountAboveMaximum { actual, maximum } => {
                write!(formatter, "count {actual} exceeds the maximum of {maximum}")
            }
            Self::FiniteKind { actual } => {
                write!(formatter, "finite number must be a float, got {actual}")
            }
            Self::NonFinite { actual } => write!(formatter, "number must be finite, got {actual}"),
            Self::UnitIntervalKind { actual } => {
                write!(
                    formatter,
                    "expected a float in the unit interval, got {actual}"
                )
            }
            Self::NonFiniteUnitInterval { actual } => {
                write!(
                    formatter,
                    "expected a finite value in the unit interval, got {actual}"
                )
            }
            Self::OutsideUnitInterval { actual } => {
                write!(
                    formatter,
                    "value must be between 0 and 1 inclusive, got {actual}"
                )
            }
            Self::TagKind { actual } => {
                write!(formatter, "tag must be a string, got {actual}")
            }
            Self::UnknownTag { actual, allowed } => write!(
                formatter,
                "unrecognized tag {} ({})",
                Quoted(actual),
                spelling::allowed(allowed.iter().map(|tag| Quoted(tag)))
            ),
            Self::StringKind { actual } => {
                write!(formatter, "text must be a string, got {actual}")
            }
            Self::CanonicalTextKind { domain, actual } => {
                write!(
                    formatter,
                    "{} must be a string, got {actual}",
                    domain.noun()
                )
            }
            Self::InvalidLabel { actual, source } => {
                write!(formatter, "invalid label {}: {source}", Quoted(actual))
            }
            Self::InvalidAgentHarnessName(error) => {
                write!(formatter, "invalid agent harness name: {error}")
            }
            Self::InvalidAgentTerminalName(_) => {
                formatter.write_str("agent terminal name must not be empty")
            }
            Self::InvalidTypeExpr(error) => write!(formatter, "invalid type expression: {error}"),
            Self::NonGroundTypeExpr => {
                formatter.write_str("type expression contains an unresolved variable")
            }
            Self::PayloadPath(error) => error.fmt(formatter),
        }
    }
}

impl Error for ConfigDecodeError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Unresolved(error) => Some(error),
            Self::InvalidLabel { source, .. } => Some(source),
            Self::InvalidAgentHarnessName(error) | Self::InvalidAgentTerminalName(error) => {
                Some(error)
            }
            Self::InvalidTypeExpr(error) => Some(error),
            Self::PayloadPath(error) => Some(error),
            Self::IntervalKind { .. }
            | Self::IntervalListKind { .. }
            | Self::NegativeInterval { .. }
            | Self::ZeroInterval
            | Self::CountKind { .. }
            | Self::CountBelowMinimum { .. }
            | Self::CountAboveMaximum { .. }
            | Self::FiniteKind { .. }
            | Self::NonFinite { .. }
            | Self::UnitIntervalKind { .. }
            | Self::NonFiniteUnitInterval { .. }
            | Self::OutsideUnitInterval { .. }
            | Self::TagKind { .. }
            | Self::UnknownTag { .. }
            | Self::StringKind { .. }
            | Self::CanonicalTextKind { .. }
            | Self::NonGroundTypeExpr => None,
        }
    }
}

fn interval_millis(value: &Value) -> Result<Millis, ConfigDecodeError> {
    match value {
        Value::Int(raw) => u64::try_from(*raw)
            .map(Millis::new)
            .map_err(|_| ConfigDecodeError::NegativeInterval { actual: *raw }),
        Value::UInt(raw) => Ok(Millis::new(*raw)),
        _ => Err(ConfigDecodeError::IntervalKind {
            actual: value.kind(),
        }),
    }
}

fn nonzero_interval_millis(value: &Value) -> Result<NonZeroMillis, ConfigDecodeError> {
    NonZeroMillis::new(interval_millis(value)?.get()).map_err(|_| ConfigDecodeError::ZeroInterval)
}

fn interval_items(value: &Value) -> Result<&[Value], ConfigDecodeError> {
    match value {
        Value::Array(items) => Ok(items),
        _ => Err(ConfigDecodeError::IntervalListKind {
            actual: value.kind(),
        }),
    }
}

impl IntegerCount {
    fn decode_count(&self, value: &Value) -> Result<i64, ConfigDecodeError> {
        let integer = value.as_int().ok_or(ConfigDecodeError::CountKind {
            actual: value.kind(),
        })?;
        let minimum = self.minimum.tag();
        if integer < minimum {
            return Err(ConfigDecodeError::CountBelowMinimum {
                actual: integer,
                minimum,
            });
        }
        if let Some(maximum) = self.maximum
            && integer > maximum.get()
        {
            return Err(ConfigDecodeError::CountAboveMaximum {
                actual: integer,
                maximum: maximum.get(),
            });
        }
        Ok(integer)
    }
}

impl ClosedTags {
    fn decode_tag<'v>(&self, value: &'v Value) -> Result<&'v str, ConfigDecodeError> {
        let tag = value.as_str().ok_or(ConfigDecodeError::TagKind {
            actual: value.kind(),
        })?;
        if !self.contains(tag) {
            return Err(ConfigDecodeError::UnknownTag {
                actual: tag.to_owned(),
                allowed: self.iter().map(str::to_owned).collect(),
            });
        }
        Ok(tag)
    }
}

impl ConfigConstraint {
    pub fn judge(&self, value: &Value) -> Result<(), ConfigDecodeError> {
        fn judged<K: SlotKind>(kind: &K, value: &Value) -> Result<(), ConfigDecodeError> {
            kind.decode(value).map(drop)
        }
        match self {
            Self::Interval(IntervalDomain::Milliseconds) => judged(&Interval, value),
            Self::Interval(IntervalDomain::NonZeroMilliseconds) => judged(&NonZeroInterval, value),
            Self::IntegerCount(count) => judged(count, value),
            Self::FiniteNumber => judged(&Finite, value),
            Self::ClosedUnitInterval => judged(&UnitInterval, value),
            Self::ClosedTags(tags) => judged(tags, value),
            Self::CanonicalText(domain) => match domain.parser() {
                Err(unresolved) => Err(ConfigDecodeError::Unresolved(unresolved)),
                Ok(TextParser::Label) => judged(&LabelText, value),
                Ok(TextParser::AgentHarnessName) => judged(&HarnessName, value),
                Ok(TextParser::AgentTerminalName) => judged(&TerminalName, value),
            },
            Self::CanonicalTypeExpr => judged(&TypeExpr, value),
            Self::CanonicalBaseStream => judged(&BaseStreamTypeExpr, value),
            Self::ExactPayloadPath => judged(&ExactPath, value),
            Self::IntervalList(domain) => interval_items(value)?
                .iter()
                .try_for_each(|item| Self::Interval(*domain).judge(item)),
        }
    }

    pub fn accepts_value(&self, value: &Value) -> Result<bool, UnresolvedConfigConstraint> {
        match self.judge(value) {
            Err(ConfigDecodeError::Unresolved(unresolved)) => Err(unresolved),
            judged => Ok(judged.is_ok()),
        }
    }

    #[must_use]
    pub const fn unresolved_dependency(&self) -> Option<UnresolvedConfigConstraint> {
        match self {
            Self::CanonicalText(domain) => match domain.parser() {
                Ok(_) => None,
                Err(unresolved) => Some(unresolved),
            },
            Self::Interval(_)
            | Self::IntervalList(_)
            | Self::IntegerCount(_)
            | Self::FiniteNumber
            | Self::ClosedUnitInterval
            | Self::ClosedTags(_)
            | Self::CanonicalTypeExpr
            | Self::CanonicalBaseStream
            | Self::ExactPayloadPath => None,
        }
    }

    #[must_use]
    const fn required_base_shape(&self) -> Option<BaseShape> {
        match self {
            Self::Interval(_) | Self::IntervalList(_) | Self::IntegerCount(_) => {
                Some(BaseShape::Int)
            }
            Self::FiniteNumber | Self::ClosedUnitInterval => Some(BaseShape::Float),
            Self::ClosedTags(_) | Self::CanonicalText(_) => Some(BaseShape::String),
            Self::CanonicalTypeExpr | Self::CanonicalBaseStream | Self::ExactPayloadPath => None,
        }
    }

    #[must_use]
    const fn over_items(&self) -> bool {
        matches!(self, Self::IntervalList(_))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UnresolvedConfigConstraint {
    NameParser,
    AgentHarnessNameParser,
    ToolNameParser,
    ModelProviderNameParser,
    ModelNameParser,
    CanonicalTypeExprValueEncoding,
}

impl fmt::Display for UnresolvedConfigConstraint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let dependency = match self {
            Self::NameParser => "canonical authoring name parser",
            Self::AgentHarnessNameParser => "canonical parser for agent harness names",
            Self::ToolNameParser => "canonical parser for tool names",
            Self::ModelProviderNameParser => "canonical parser for model provider names",
            Self::ModelNameParser => "canonical parser for model names",
            Self::CanonicalTypeExprValueEncoding => "canonical type-expression Value encoding",
        };
        write!(
            formatter,
            "config constraint depends on {dependency}, which is unresolved"
        )
    }
}

impl Error for UnresolvedConfigConstraint {}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConfigSpace {
    shape: Shape,
    constraint: Option<ConfigConstraint>,
}

impl ConfigSpace {
    #[must_use]
    pub const fn unconstrained(shape: Shape) -> Self {
        Self {
            shape,
            constraint: None,
        }
    }

    pub fn try_new(shape: Shape, constraint: ConfigConstraint) -> Result<Self, ConfigSpaceError> {
        if let Some(required) = constraint.required_base_shape() {
            let constrained = match (&shape, constraint.over_items()) {
                (Shape::Array(item), true) => Some(item.as_ref()),
                (Shape::Any, _) | (_, false) => Some(&shape),
                (_, true) => None,
            };
            let shape_is_compatible = match constrained {
                None => false,
                Some(Shape::Any) => true,
                Some(Shape::Base(actual)) => *actual == required,
                Some(Shape::Object { .. } | Shape::Array(_) | Shape::Var(_)) => false,
            };
            if !shape_is_compatible {
                return Err(ConfigSpaceError::IncompatibleShape { required });
            }
        }

        Ok(Self {
            shape,
            constraint: Some(constraint),
        })
    }

    #[must_use]
    pub const fn shape(&self) -> &Shape {
        &self.shape
    }

    #[must_use]
    pub const fn constraint(&self) -> Option<&ConfigConstraint> {
        self.constraint.as_ref()
    }

    pub fn unary_readiness(&self) -> Result<(), UnresolvedConfigConstraint> {
        match self
            .constraint
            .as_ref()
            .and_then(ConfigConstraint::unresolved_dependency)
        {
            Some(unresolved) => Err(unresolved),
            None => Ok(()),
        }
    }

    pub fn accepts(&self, value: &Value) -> Result<bool, UnresolvedConfigConstraint> {
        if !value_matches_shape(value, &self.shape) {
            return Ok(false);
        }
        self.accepts_constraint(value)
    }

    fn accepts_constraint(&self, value: &Value) -> Result<bool, UnresolvedConfigConstraint> {
        match &self.constraint {
            Some(constraint) => constraint.accepts_value(value),
            None => Ok(true),
        }
    }
}

impl ConfigSpace {
    #[must_use]
    pub fn allowed(&self) -> String {
        let phrase = match &self.constraint {
            Some(ConfigConstraint::ClosedTags(tags)) => {
                let tags: Vec<&str> = tags.iter().collect();
                return spelling::allowed(tags.iter().map(|tag| Quoted(tag))).to_string();
            }
            Some(ConfigConstraint::Interval(IntervalDomain::Milliseconds)) => {
                "whole milliseconds".to_owned()
            }
            Some(ConfigConstraint::Interval(IntervalDomain::NonZeroMilliseconds)) => {
                "positive whole milliseconds".to_owned()
            }
            Some(ConfigConstraint::IntervalList(IntervalDomain::Milliseconds)) => {
                "a list of whole milliseconds".to_owned()
            }
            Some(ConfigConstraint::IntervalList(IntervalDomain::NonZeroMilliseconds)) => {
                "a list of positive whole milliseconds".to_owned()
            }
            Some(ConfigConstraint::IntegerCount(count)) => match count.maximum() {
                Some(maximum) => format!(
                    "integers from {} to {}",
                    count.minimum().tag(),
                    maximum.get()
                ),
                None => format!("integers of at least {}", count.minimum().tag()),
            },
            Some(ConfigConstraint::FiniteNumber) => "finite floats".to_owned(),
            Some(ConfigConstraint::ClosedUnitInterval) => "floats from 0 to 1".to_owned(),
            Some(ConfigConstraint::CanonicalText(domain)) => format!("{}", domain.noun()),
            Some(ConfigConstraint::CanonicalTypeExpr) => "a type expression".to_owned(),
            Some(ConfigConstraint::CanonicalBaseStream) => {
                "a stream type expression with a base item shape".to_owned()
            }
            Some(ConfigConstraint::ExactPayloadPath) => "a payload path".to_owned(),
            None => spelling::ShapeText(&self.shape).to_string(),
        };
        spelling::allowed([phrase]).to_string()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConfigSpaceError {
    IncompatibleShape { required: BaseShape },
}

impl fmt::Display for ConfigSpaceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self::IncompatibleShape { required } = self;
        write!(formatter, "config constraint requires the {required} shape")
    }
}

impl Error for ConfigSpaceError {}

#[derive(Clone, Debug, PartialEq)]
pub enum Required {
    Mandatory,
    Optional {
        default: Value,
    },
    Omittable {
        absent: Option<crate::types::Flow>,
    },
}

circular_core::closed_table! {
    /// Wire arms of the create-input Required projection.
    pub enum RequiredArm: i64 {
        Mandatory = 1,
        Optional = 2,
        Omittable = 3,
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SnippetSlot {
    mode: EvalMode,
    inlets: Box<[PortId]>,
}

impl SnippetSlot {
    #[must_use]
    pub const fn new(mode: EvalMode, inlets: Box<[PortId]>) -> Self {
        Self { mode, inlets }
    }

    #[must_use]
    pub const fn mode(&self) -> EvalMode {
        self.mode
    }

    #[must_use]
    pub const fn inlets(&self) -> &[PortId] {
        &self.inlets
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConfigSlot {
    space: ConfigSpace,
    required: Required,
    snippet: Option<SnippetSlot>,
    preserve_omission: bool,
    /// The value a create form opens a mandatory or omittable slot at. It is the
    /// registration's suggestion, carried only in the slot projection's start and the create
    /// draft (`CreateInputSchema::draft`), never in an admitted value: a mandatory slot stays
    /// mandatory, and an omittable slot an author left out stays absent.
    start: Option<Value>,
    pub label: Option<String>,
    pub description: Option<String>,
    pub group: Option<String>,
}

impl ConfigSlot {
    pub fn try_new(
        space: ConfigSpace,
        required: Required,
        snippet: Option<SnippetSlot>,
    ) -> Result<Self, ConfigSlotError> {
        if let Required::Optional { default } = &required {
            match space.accepts(default) {
                Ok(true) => {}
                Ok(false) => return Err(ConfigSlotError::DefaultOutsideSpace),
                Err(unresolved) => {
                    return Err(ConfigSlotError::DefaultConstraintUnresolved(unresolved));
                }
            }
            if snippet.is_some() {
                return Err(ConfigSlotError::SnippetDefaultValidationUnavailable);
            }
        }

        Ok(Self {
            space,
            required,
            snippet,
            preserve_omission: false,
            start: None,
            label: None,
            description: None,
            group: None,
        })
    }

    pub(crate) fn preserving_omission(mut self) -> Self {
        assert!(matches!(self.required, Required::Optional { .. }));
        self.preserve_omission = true;
        self
    }

    #[must_use]
    pub const fn space(&self) -> &ConfigSpace {
        &self.space
    }

    #[must_use]
    pub const fn required(&self) -> &Required {
        &self.required
    }

    #[must_use]
    pub const fn snippet(&self) -> Option<&SnippetSlot> {
        self.snippet.as_ref()
    }

    #[must_use]
    pub(crate) fn with_text(mut self, label: &str, description: &str) -> Self {
        self.label = Some(label.to_owned());
        self.description = Some(description.to_owned());
        self
    }

    #[must_use]
    pub(crate) fn in_group(mut self, group: &str) -> Self {
        self.group = Some(group.to_owned());
        self
    }

    /// The value a create form opens this mandatory or omittable slot at. Only those slots
    /// have one (an optional slot's default already is its starting value), and it lies in the
    /// slot's space, so a form left at it is admitted.
    /// A `StartsWhen` target carries it in the relation instead of the slot projection's
    /// `start`, and leaves it out of the draft.
    #[must_use]
    pub(crate) fn starting_at(mut self, value: Value) -> Option<Self> {
        if matches!(self.required, Required::Optional { .. })
            || self.space.accepts(&value) != Ok(true)
        {
            return None;
        }
        self.start = Some(value);
        Some(self)
    }

    /// The value a create form opens this slot at, when the registration suggests one.
    /// A `StartsWhen` target carries it in the relation instead of the slot projection's
    /// `start`, and leaves it out of the draft.
    #[must_use]
    pub const fn start(&self) -> Option<&Value> {
        self.start.as_ref()
    }

    /// An authored start takes precedence over a required container's empty
    /// structure. Optional defaults enter the draft only when omission permits.
    /// The draft and the `StartsWhen` seal both ask this rule.
    pub(crate) fn draft_value(&self) -> Option<Value> {
        match self.required() {
            Required::Mandatory => self
                .start()
                .cloned()
                .or_else(|| match self.space().shape() {
                    Shape::Object { .. } => Some(Value::Object(Default::default())),
                    Shape::Array(_) => Some(Value::array([])),
                    _ => None,
                }),
            Required::Omittable { .. } => self.start().cloned(),
            Required::Optional { default } if !self.preserve_omission => Some(default.clone()),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConfigSlotError {
    DefaultOutsideSpace,
    DefaultConstraintUnresolved(UnresolvedConfigConstraint),
    SnippetDefaultValidationUnavailable,
}

impl fmt::Display for ConfigSlotError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::DefaultOutsideSpace => {
                "optional config default does not belong to the declared config space"
            }
            Self::DefaultConstraintUnresolved(unresolved) => {
                return write!(
                    formatter,
                    "optional config default requires unresolved constraint dependency: {unresolved}"
                );
            }
            Self::SnippetDefaultValidationUnavailable => {
                "optional snippet default cannot be admitted before the canonical snippet parser"
            }
        };
        formatter.write_str(message)
    }
}

impl Error for ConfigSlotError {}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SuppressRule {
    NamedOnly,
    Equal(CompareTarget),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CompareTarget {
    Fixed(PayloadPath),
    FromConfig(ConfigPath),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SuppressDecl {
    rules: BTreeMap<Name, SuppressRule>,
}

impl SuppressDecl {
    pub fn try_from_entries(
        entries: impl IntoIterator<Item = (Name, SuppressRule)>,
    ) -> Result<Self, SuppressDeclError> {
        let mut rules = BTreeMap::new();
        for (reason, rule) in entries {
            match rules.entry(reason) {
                MapEntry::Vacant(entry) => {
                    entry.insert(rule);
                }
                MapEntry::Occupied(entry) => {
                    return Err(SuppressDeclError::DuplicateReason(entry.key().clone()));
                }
            }
        }
        if rules.is_empty() {
            return Err(SuppressDeclError::Empty);
        }
        Ok(Self { rules })
    }

    #[must_use]
    pub fn get(&self, reason: &Name) -> Option<&SuppressRule> {
        self.rules.get(reason)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.rules.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&Name, &SuppressRule)> {
        self.rules.iter()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SuppressDeclError {
    Empty,
    DuplicateReason(Name),
}

impl fmt::Display for SuppressDeclError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => formatter.write_str("suppression declaration must not be empty"),
            Self::DuplicateReason(reason) => {
                write!(formatter, "duplicate suppression reason {reason:?}")
            }
        }
    }
}

impl Error for SuppressDeclError {}

/// Registration-owned presentation and refinements for one declared object field.
pub(crate) struct FieldAnnotation {
    label: &'static str,
    description: &'static str,
    pub group: Option<&'static str>,
    space: Option<ConfigSpace>,
    start: Option<Value>,
}

impl FieldAnnotation {
    pub(crate) const fn new(label: &'static str, description: &'static str) -> Self {
        Self {
            label,
            description,
            group: None,
            space: None,
            start: None,
        }
    }

    pub(crate) fn constrained_by(mut self, space: ConfigSpace) -> Self {
        self.space = Some(space);
        self
    }

    pub(crate) fn starting_at(mut self, value: Value) -> Self {
        self.start = Some(value);
        self
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct IncompleteRelations;

#[derive(Clone, Debug, PartialEq)]
struct IncompleteConfigSchemaFrame {
    slots: BTreeMap<ConfigPath, ConfigSlot>,
    _relations: IncompleteRelations,
    suppress: Option<SuppressDecl>,
    create_inputs: Option<CompleteCreateInputFrame>,
    create_input_stop_line: Option<&'static str>,
}

/// Registry-owned create-input relations. `StartsWhen` conditions a draft starting value that is also the
/// meaning of the unwritten slot.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CreateInputRelation {
    /// Values of the object at `at` must be pairwise structurally distinct.
    /// Route uses this to keep one match value from naming two output ports;
    /// the arm itself is actor-agnostic and can be reused by any registration.
    UniqueObjectValues { at: ConfigPath },
    /// `at` must be absent when `present` is present.
    ForbiddenWhenPresent { at: ConfigPath, present: ConfigPath },
    /// When `at` is present, `other` must hold this text value.
    RequiresValue {
        at: ConfigPath,
        other: ConfigPath,
        value: &'static str,
    },
    /// The starting value registered with `starting_at` for `at` stands only when
    /// `when` holds one of the deployment's values. Those values are deployment
    /// facts, not registration data: the values whose declared default for `at` is
    /// that starting value, so an unwritten `at` means it there too. This relation
    /// refuses nothing.
    StartsWhen { at: ConfigPath, when: ConfigPath },
}

circular_core::closed_table! {
    /// Wire arms of the create-input CreateInputRelation projection.
    pub enum CreateInputRelationArm: i64 {
        UniqueObjectValues = 1,
        ForbiddenWhenPresent = 3,
        StartsWhen = 4,
        RequiresValue = 5,
    }
    retired: [2];
}

#[derive(Clone, Debug, PartialEq)]
struct CompleteCreateInputFrame {
    relations: Vec<CreateInputRelation>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConfigSchema {
    incomplete: IncompleteConfigSchemaFrame,
}

/// A registration can publish only a schema whose create inputs have been sealed.
#[derive(Debug)]
pub struct SealedConfigSchema(ConfigSchema);

impl SealedConfigSchema {
    pub(crate) const fn empty() -> Self {
        Self(ConfigSchema::empty())
    }
}

impl From<SealedConfigSchema> for ConfigSchema {
    fn from(schema: SealedConfigSchema) -> Self {
        schema.0
    }
}

impl ConfigSchema {
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            incomplete: IncompleteConfigSchemaFrame {
                slots: BTreeMap::new(),
                _relations: IncompleteRelations,
                suppress: None,
                create_inputs: Some(CompleteCreateInputFrame {
                    relations: Vec::new(),
                }),
                create_input_stop_line: None,
            },
        }
    }

    pub(crate) fn try_from_parts(
        entries: impl IntoIterator<Item = (ConfigPath, ConfigSlot)>,
        suppress: Option<SuppressDecl>,
    ) -> Result<Self, DuplicateConfigPath> {
        let mut slots = BTreeMap::new();
        for (path, slot) in entries {
            match slots.entry(path) {
                MapEntry::Vacant(entry) => {
                    entry.insert(slot);
                }
                MapEntry::Occupied(entry) => {
                    return Err(DuplicateConfigPath {
                        path: entry.key().clone(),
                    });
                }
            }
        }

        Ok(Self {
            incomplete: IncompleteConfigSchemaFrame {
                slots,
                _relations: IncompleteRelations,
                suppress,
                create_inputs: None,
                create_input_stop_line: None,
            },
        })
    }

    /// Attach the producer-owned reason this incomplete frame cannot yet be
    /// used for actor creation. The reason is projected to clients only as an
    /// unavailable fact; it never promotes the visible slots to admission.
    pub(crate) fn with_create_input_stop_line(mut self, stop_line: &'static str) -> Self {
        assert!(
            !stop_line.trim().is_empty(),
            "create-input stop line must be nonempty"
        );
        assert!(
            self.incomplete.create_inputs.is_none(),
            "a sealed create-input contract cannot also carry a stop line"
        );
        self.incomplete.create_input_stop_line = Some(stop_line);
        self
    }

    fn derive_field_slots(
        parent: &ConfigPath,
        shape: &Shape,
        annotations: &mut BTreeMap<ConfigPath, FieldAnnotation>,
        slots: &mut Vec<(ConfigPath, ConfigSlot)>,
    ) -> Result<(), CreateInputSealError> {
        let Shape::Object {
            fields,
            open: false,
        } = shape
        else {
            return Ok(());
        };
        for (name, shape) in fields.as_slice() {
            let path = parent.clone().join_key(name.as_str());
            let annotation = annotations
                .remove(&path)
                .filter(|field| {
                    !field.label.trim().is_empty() && !field.description.trim().is_empty()
                })
                .ok_or_else(|| CreateInputSealError::MissingFieldText(path.clone()))?;
            let space = match annotation.space {
                Some(space) if space.shape() != shape => {
                    return Err(CreateInputSealError::UnsupportedPath(path));
                }
                Some(space) => space,
                None => ConfigSpace::unconstrained(shape.clone()),
            };
            let mut slot = ConfigSlot::try_new(space, Required::Mandatory, None)
                .expect("a derived field is mandatory and has no default")
                .with_text(annotation.label, annotation.description);
            if let Some(group) = annotation.group {
                slot = slot.in_group(group);
            }
            if let Some(start) = annotation.start {
                slot = slot
                    .starting_at(start)
                    .ok_or_else(|| CreateInputSealError::InvalidFieldStart(path.clone()))?;
            }
            Self::derive_field_slots(&path, shape, annotations, slots)?;
            slots.push((path, slot));
        }
        Ok(())
    }

    /// Build a registration-owned create-input subset whose complete
    /// admission is represented by exact object-field slots, executable unary
    /// constraints, canonical snippet parsers, and the closed relation arms.
    ///
    /// This constructor is crate-private on purpose: a downstream client
    /// cannot promote the incomplete frame merely because it can display its
    /// slots. Registration source code must make the completeness claim.
    pub(crate) fn try_from_create_parts(
        entries: impl IntoIterator<Item = (ConfigPath, ConfigSlot)>,
        fields: impl IntoIterator<Item = (ConfigPath, FieldAnnotation)>,
        relations: impl IntoIterator<Item = CreateInputRelation>,
        suppress: Option<SuppressDecl>,
    ) -> Result<SealedConfigSchema, CreateInputSealError> {
        let mut annotations = BTreeMap::new();
        for (path, annotation) in fields {
            match annotations.entry(path) {
                MapEntry::Vacant(entry) => {
                    entry.insert(annotation);
                }
                MapEntry::Occupied(entry) => {
                    return Err(CreateInputSealError::DuplicatePath(DuplicateConfigPath {
                        path: entry.key().clone(),
                    }));
                }
            }
        }
        let mut schema =
            Self::try_from_parts(entries, suppress).map_err(CreateInputSealError::DuplicatePath)?;
        let mut children = Vec::new();
        for (path, slot) in schema.iter() {
            if !matches!(path.segments(), [Segment::Key(_)]) {
                return Err(CreateInputSealError::UnsupportedPath(path.clone()));
            }
            Self::derive_field_slots(path, slot.space().shape(), &mut annotations, &mut children)?;
            if let Some(snippet) = slot.snippet() {
                let mut seen = BTreeSet::new();
                for inlet in snippet.inlets() {
                    if !seen.insert(inlet.as_str()) {
                        return Err(CreateInputSealError::DuplicateSnippetInlet {
                            path: path.clone(),
                            inlet: inlet.as_str().to_owned(),
                        });
                    }
                }
            }
        }
        if let Some((path, _)) = annotations.pop_first() {
            return Err(CreateInputSealError::UnsupportedPath(path));
        }
        schema.incomplete.slots.extend(children);
        schema
            .confirmed_unary_readiness()
            .map_err(CreateInputSealError::Unary)?;
        schema
            .suppression_admission_status()
            .map_err(CreateInputSealError::Suppression)?;

        let relations = relations.into_iter().collect::<Vec<_>>();
        let mut identities = BTreeSet::new();
        let mut start_targets = BTreeSet::new();
        for relation in &relations {
            let (arm, at, present) = match relation {
                CreateInputRelation::UniqueObjectValues { at } => {
                    (CreateInputRelationArm::UniqueObjectValues.tag(), at, None)
                }
                CreateInputRelation::ForbiddenWhenPresent { at, present } => (
                    CreateInputRelationArm::ForbiddenWhenPresent.tag(),
                    at,
                    Some(present),
                ),
                CreateInputRelation::StartsWhen { at, when } => {
                    (CreateInputRelationArm::StartsWhen.tag(), at, Some(when))
                }
                CreateInputRelation::RequiresValue { at, other, .. } => {
                    (CreateInputRelationArm::RequiresValue.tag(), at, Some(other))
                }
            };
            if !identities.insert((arm, at, present)) {
                return Err(CreateInputSealError::DuplicateRelation(at.clone()));
            }
            let Some(slot) = schema.get(at) else {
                return Err(CreateInputSealError::MissingRelationTarget(at.clone()));
            };
            if let Some(present) = present {
                let Some(condition) = schema.get(present) else {
                    return Err(CreateInputSealError::MissingRelationTarget(present.clone()));
                };
                if matches!(relation, CreateInputRelation::StartsWhen { .. })
                    && (slot.start().is_none()
                        || condition.draft_value().is_some()
                        || !start_targets.insert(at))
                {
                    return Err(CreateInputSealError::InvalidStartsWhen(at.clone()));
                }
            } else if !matches!(slot.space().shape(), Shape::Object { .. }) {
                return Err(CreateInputSealError::RelationTargetNotObject(at.clone()));
            }
        }
        schema.incomplete.create_inputs = Some(CompleteCreateInputFrame { relations });
        Ok(SealedConfigSchema(schema))
    }

    #[must_use]
    pub fn get(&self, path: &ConfigPath) -> Option<&ConfigSlot> {
        self.incomplete.slots.get(path)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.incomplete.slots.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.incomplete.slots.is_empty() && self.incomplete.suppress.is_none()
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&ConfigPath, &ConfigSlot)> {
        self.incomplete.slots.iter()
    }

    #[must_use]
    pub(crate) fn top_level_slot(&self, key: &str) -> Option<&ConfigSlot> {
        self.iter()
            .find_map(|(path, slot)| (top_level_key(path) == Some(key)).then_some(slot))
    }

    #[must_use]
    pub const fn suppress(&self) -> Option<&SuppressDecl> {
        self.incomplete.suppress.as_ref()
    }

    /// The complete create-input view, only when registration construction
    /// explicitly sealed this schema. The ordinary incomplete frame never
    /// promotes itself from client-visible metadata.
    pub fn create_inputs(&self) -> Result<CreateInputSchema<'_>, CreateInputUnavailable> {
        self.incomplete
            .create_inputs
            .as_ref()
            .map(|complete| CreateInputSchema {
                schema: self,
                complete,
            })
            .ok_or(CreateInputUnavailable {
                stop_line: self.incomplete.create_input_stop_line,
            })
    }

    pub fn confirmed_unary_readiness(&self) -> Result<(), ConfigUnaryReadinessError> {
        for (path, slot) in self.iter() {
            if let Err(dependency) = slot.space().unary_readiness() {
                return Err(ConfigUnaryReadinessError {
                    path: path.clone(),
                    dependency,
                });
            }
        }
        Ok(())
    }

    pub fn suppression_admission_status(&self) -> Result<(), SuppressionAdmissionError> {
        if let Some(declaration) = &self.incomplete.suppress {
            for (reason, rule) in declaration.iter() {
                if let SuppressRule::Equal(CompareTarget::FromConfig(path)) = rule {
                    let Some(slot) = self.get(path) else {
                        return Err(SuppressionAdmissionError::MissingConfigPath {
                            reason: reason.clone(),
                            path: path.clone(),
                        });
                    };
                    if !matches!(
                        slot.space().constraint(),
                        Some(ConfigConstraint::ExactPayloadPath)
                    ) {
                        return Err(SuppressionAdmissionError::TargetConstraintMismatch {
                            reason: reason.clone(),
                            path: path.clone(),
                        });
                    }
                    if slot.snippet().is_some() {
                        return Err(SuppressionAdmissionError::TargetHasSnippet {
                            reason: reason.clone(),
                            path: path.clone(),
                        });
                    }
                }
            }
        }
        Ok(())
    }
}

fn top_level_key(path: &ConfigPath) -> Option<&str> {
    match path.segments() {
        [Segment::Key(key)] => Some(key),
        _ => None,
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConfigRejection {
    NotObject(NotObject),
    Unknown {
        key: String,
        registered: Vec<String>,
    },
    Missing(&'static str),
    Slot {
        slot: &'static str,
        error: ConfigDecodeError,
    },
}

impl ConfigRejection {
    pub(crate) fn slot(&self) -> Option<&'static str> {
        match self {
            Self::Missing(slot) | Self::Slot { slot, .. } => Some(slot),
            Self::NotObject(_) | Self::Unknown { .. } => None,
        }
    }
}

fn fmt_unknown_config_field(
    formatter: &mut fmt::Formatter<'_>,
    key: &str,
    registered: &[String],
) -> fmt::Result {
    write!(
        formatter,
        "unknown config field {} ({})",
        Quoted(key),
        spelling::allowed(registered.iter().map(|name| Quoted(name))),
    )
}

impl fmt::Display for ConfigRejection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotObject(rejection) => write!(
                formatter,
                "config must be an object, got {}",
                rejection.actual
            ),
            Self::Unknown { key, registered } => {
                fmt_unknown_config_field(formatter, key, registered)
            }
            Self::Missing(slot) => write!(formatter, "config.{slot} is missing"),
            Self::Slot { slot, error } => write!(formatter, "config.{slot}: {error}"),
        }
    }
}

impl Error for ConfigRejection {}

pub(crate) trait SlotKind {
    type Out;
    fn space(&self) -> ConfigSpace;
    fn decode(&self, value: &Value) -> Result<Self::Out, ConfigDecodeError>;
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Text;

impl SlotKind for Text {
    type Out = String;
    fn space(&self) -> ConfigSpace {
        ConfigSpace::unconstrained(Shape::Base(BaseShape::String))
    }
    fn decode(&self, value: &Value) -> Result<String, ConfigDecodeError> {
        value
            .as_str()
            .map(str::to_owned)
            .ok_or(ConfigDecodeError::StringKind {
                actual: value.kind(),
            })
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Interval;

impl SlotKind for Interval {
    type Out = Millis;
    fn space(&self) -> ConfigSpace {
        interval_space(IntervalDomain::Milliseconds)
    }
    fn decode(&self, value: &Value) -> Result<Millis, ConfigDecodeError> {
        interval_millis(value)
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct NonZeroInterval;

impl SlotKind for NonZeroInterval {
    type Out = NonZeroMillis;
    fn space(&self) -> ConfigSpace {
        interval_space(IntervalDomain::NonZeroMilliseconds)
    }
    fn decode(&self, value: &Value) -> Result<NonZeroMillis, ConfigDecodeError> {
        nonzero_interval_millis(value)
    }
}

pub(crate) fn interval_space(domain: IntervalDomain) -> ConfigSpace {
    ConfigSpace::try_new(
        Shape::Base(BaseShape::Int),
        ConfigConstraint::Interval(domain),
    )
    .expect("an interval constraint has its integer shape")
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct NonZeroIntervalList;

impl SlotKind for NonZeroIntervalList {
    type Out = Box<[NonZeroMillis]>;
    fn space(&self) -> ConfigSpace {
        interval_list_space(IntervalDomain::NonZeroMilliseconds)
    }
    fn decode(&self, value: &Value) -> Result<Box<[NonZeroMillis]>, ConfigDecodeError> {
        interval_items(value)?
            .iter()
            .map(nonzero_interval_millis)
            .collect()
    }
}

pub(crate) fn interval_list_space(domain: IntervalDomain) -> ConfigSpace {
    ConfigSpace::try_new(
        Shape::Array(Box::new(Shape::Base(BaseShape::Int))),
        ConfigConstraint::IntervalList(domain),
    )
    .expect("an interval list constraint has its integer item shape")
}

impl SlotKind for IntegerCount {
    type Out = i64;
    fn space(&self) -> ConfigSpace {
        ConfigSpace::try_new(
            Shape::Base(BaseShape::Int),
            ConfigConstraint::IntegerCount(self.clone()),
        )
        .expect("a count constraint has its integer shape")
    }
    fn decode(&self, value: &Value) -> Result<i64, ConfigDecodeError> {
        self.decode_count(value)
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct PositiveCount;

impl PositiveCount {
    fn count() -> IntegerCount {
        IntegerCount::try_new(IntegerMinimum::One, None)
            .expect("an unbounded positive integer count is canonical")
    }
}

impl SlotKind for PositiveCount {
    type Out = std::num::NonZeroU64;
    fn space(&self) -> ConfigSpace {
        Self::count().space()
    }
    fn decode(&self, value: &Value) -> Result<std::num::NonZeroU64, ConfigDecodeError> {
        let count = Self::count().decode_count(value)?;
        u64::try_from(count)
            .ok()
            .and_then(std::num::NonZeroU64::new)
            .ok_or(ConfigDecodeError::CountBelowMinimum {
                actual: count,
                minimum: 1,
            })
    }
}

impl SlotKind for ClosedTags {
    type Out = String;
    fn space(&self) -> ConfigSpace {
        ConfigSpace::try_new(
            Shape::Base(BaseShape::String),
            ConfigConstraint::ClosedTags(self.clone()),
        )
        .expect("a closed tag constraint has its string shape")
    }
    fn decode(&self, value: &Value) -> Result<String, ConfigDecodeError> {
        self.decode_tag(value).map(str::to_owned)
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Tags(pub(crate) &'static [&'static str]);

impl Tags {
    fn closed(self) -> ClosedTags {
        ClosedTags::try_from_members(self.0.iter().copied())
            .expect("a registered closed tag set is non-empty and unique")
    }
}

impl SlotKind for Tags {
    type Out = String;
    fn space(&self) -> ConfigSpace {
        self.closed().space()
    }
    fn decode(&self, value: &Value) -> Result<String, ConfigDecodeError> {
        self.closed().decode(value)
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Spelled<T: 'static> {
    arms: &'static [T],
    spelling: fn(T) -> &'static str,
}

impl<T: Copy> Spelled<T> {
    pub(crate) const fn new(arms: &'static [T], spelling: fn(T) -> &'static str) -> Self {
        Self { arms, spelling }
    }

    fn closed(self) -> ClosedTags {
        ClosedTags::try_from_members(self.arms.iter().map(|arm| (self.spelling)(*arm)))
            .expect("a closed table has non-empty distinct spellings")
    }
}

impl<T: Copy> SlotKind for Spelled<T> {
    type Out = T;
    fn space(&self) -> ConfigSpace {
        self.closed().space()
    }
    fn decode(&self, value: &Value) -> Result<T, ConfigDecodeError> {
        let tag = value.as_str().ok_or(ConfigDecodeError::TagKind {
            actual: value.kind(),
        })?;
        self.arms
            .iter()
            .copied()
            .find(|arm| (self.spelling)(*arm) == tag)
            .ok_or_else(|| ConfigDecodeError::UnknownTag {
                actual: tag.to_owned(),
                allowed: self
                    .arms
                    .iter()
                    .map(|arm| (self.spelling)(*arm).to_owned())
                    .collect(),
            })
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Finite;

impl SlotKind for Finite {
    type Out = f64;
    fn space(&self) -> ConfigSpace {
        ConfigSpace::try_new(
            Shape::Base(BaseShape::Float),
            ConfigConstraint::FiniteNumber,
        )
        .expect("the finite-number constraint has its float shape")
    }
    fn decode(&self, value: &Value) -> Result<f64, ConfigDecodeError> {
        let Value::Float(raw) = value else {
            return Err(ConfigDecodeError::FiniteKind {
                actual: value.kind(),
            });
        };
        let number = raw.get();
        if !number.is_finite() {
            return Err(ConfigDecodeError::NonFinite { actual: *raw });
        }
        Ok(number)
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct UnitInterval;

impl SlotKind for UnitInterval {
    type Out = f64;
    fn space(&self) -> ConfigSpace {
        ConfigSpace::try_new(
            Shape::Base(BaseShape::Float),
            ConfigConstraint::ClosedUnitInterval,
        )
        .expect("the unit-interval constraint has its float shape")
    }
    fn decode(&self, value: &Value) -> Result<f64, ConfigDecodeError> {
        let Value::Float(raw) = value else {
            return Err(ConfigDecodeError::UnitIntervalKind {
                actual: value.kind(),
            });
        };
        let number = raw.get();
        if !number.is_finite() {
            return Err(ConfigDecodeError::NonFiniteUnitInterval { actual: *raw });
        }
        if !(0.0..=1.0).contains(&number) {
            return Err(ConfigDecodeError::OutsideUnitInterval { actual: *raw });
        }
        Ok(number)
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct LabelText;

impl SlotKind for LabelText {
    type Out = Label;
    fn space(&self) -> ConfigSpace {
        ConfigSpace::try_new(
            Shape::Base(BaseShape::String),
            ConfigConstraint::CanonicalText(TextDomain::Label),
        )
        .expect("a canonical text constraint has its string shape")
    }
    fn decode(&self, value: &Value) -> Result<Label, ConfigDecodeError> {
        let text = value.as_str().ok_or(ConfigDecodeError::CanonicalTextKind {
            domain: TextDomain::Label,
            actual: value.kind(),
        })?;
        Label::try_from_owned(text.to_owned()).map_err(|source| ConfigDecodeError::InvalidLabel {
            actual: text.to_owned(),
            source,
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct HarnessName;

impl SlotKind for HarnessName {
    type Out = AgentHarnessName;
    fn space(&self) -> ConfigSpace {
        ConfigSpace::try_new(
            Shape::Base(BaseShape::String),
            ConfigConstraint::CanonicalText(TextDomain::AgentHarnessName),
        )
        .expect("a canonical text constraint has its string shape")
    }
    fn decode(&self, value: &Value) -> Result<AgentHarnessName, ConfigDecodeError> {
        let text = value.as_str().ok_or(ConfigDecodeError::CanonicalTextKind {
            domain: TextDomain::AgentHarnessName,
            actual: value.kind(),
        })?;
        AgentHarnessName::try_from_normalized(text)
            .map_err(ConfigDecodeError::InvalidAgentHarnessName)
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct TerminalName;

impl SlotKind for TerminalName {
    type Out = AgentTerminalName;
    fn space(&self) -> ConfigSpace {
        ConfigSpace::try_new(
            Shape::Base(BaseShape::String),
            ConfigConstraint::CanonicalText(TextDomain::AgentTerminalName),
        )
        .expect("a canonical text constraint has its string shape")
    }
    fn decode(&self, value: &Value) -> Result<AgentTerminalName, ConfigDecodeError> {
        let text = value.as_str().ok_or(ConfigDecodeError::CanonicalTextKind {
            domain: TextDomain::AgentTerminalName,
            actual: value.kind(),
        })?;
        AgentTerminalName::try_from_normalized(text)
            .map_err(ConfigDecodeError::InvalidAgentTerminalName)
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct TypeExpr;

impl SlotKind for TypeExpr {
    type Out = GroundFlow;
    fn space(&self) -> ConfigSpace {
        ConfigSpace::try_new(
            Shape::Array(Box::new(Shape::Any)),
            ConfigConstraint::CanonicalTypeExpr,
        )
        .expect("the type-expression constraint requires no base shape")
    }
    fn decode(&self, value: &Value) -> Result<GroundFlow, ConfigDecodeError> {
        let flow = decode_port_flow(value.clone())
            .map(flow_from_port_type)
            .map_err(ConfigDecodeError::InvalidTypeExpr)?;
        GroundFlow::try_new(flow).map_err(|_| ConfigDecodeError::NonGroundTypeExpr)
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct BaseStreamTypeExpr;

impl SlotKind for BaseStreamTypeExpr {
    type Out = GroundFlow;

    fn space(&self) -> ConfigSpace {
        ConfigSpace::try_new(
            Shape::Array(Box::new(Shape::Any)),
            ConfigConstraint::CanonicalBaseStream,
        )
        .expect("the base-stream constraint uses the canonical type-expression carrier")
    }

    fn decode(&self, value: &Value) -> Result<GroundFlow, ConfigDecodeError> {
        let flow = TypeExpr.decode(value)?;
        if !matches!(flow.as_flow(), crate::types::Flow::Stream(Shape::Base(_))) {
            return Err(ConfigDecodeError::InvalidTypeExpr(
                circular_protocol::port_type::PortTypeCodecError {
                    detail: "expected a canonical Stream(Base) type expression".into(),
                },
            ));
        }
        Ok(flow)
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ExactPath;

impl SlotKind for ExactPath {
    type Out = PayloadPath;
    fn space(&self) -> ConfigSpace {
        ConfigSpace::try_new(
            Shape::Array(Box::new(Shape::Any)),
            ConfigConstraint::ExactPayloadPath,
        )
        .expect("the payload-path constraint requires no base shape")
    }
    fn decode(&self, value: &Value) -> Result<PayloadPath, ConfigDecodeError> {
        payload_path_from_value(value).map_err(ConfigDecodeError::PayloadPath)
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Slot<K> {
    name: &'static str,
    kind: K,
}

impl<K: SlotKind> Slot<K> {
    pub(crate) const fn new(name: &'static str, kind: K) -> Self {
        Self { name, kind }
    }

    pub(crate) fn path(&self) -> ConfigPath {
        ConfigPath::root().join_key(self.name)
    }

    pub(crate) fn space(&self) -> ConfigSpace {
        self.kind.space()
    }
}

impl ConfigSchema {
    pub(crate) fn open<'v>(&self, value: &'v Value) -> Result<Fields<'v>, ConfigRejection> {
        let mut fields = Fields::open(value).map_err(ConfigRejection::NotObject)?;
        for key in self.registered_keys() {
            fields.skip(key);
        }
        match fields.unknown() {
            Some(unknown) => Err(ConfigRejection::Unknown {
                key: unknown.key,
                registered: self.registered_keys().map(str::to_owned).collect(),
            }),
            None => Ok(fields),
        }
    }

    /// Top-level keys in registration order.
    pub fn registered_keys(&self) -> impl Iterator<Item = &str> {
        self.iter().filter_map(|(path, _)| top_level_key(path))
    }

    fn registered(&self, name: &'static str) -> &ConfigSlot {
        self.top_level_slot(name)
            .unwrap_or_else(|| panic!("factory reads an unregistered config slot: {name}"))
    }

    pub(crate) fn raw<'r, 's: 'r, 'v: 'r>(
        &'s self,
        fields: &mut Fields<'v>,
        name: &'static str,
    ) -> Result<&'r Value, ConfigRejection> {
        match fields.take(name) {
            Some(value) => Ok(value),
            None => match self.registered(name).required() {
                Required::Optional { default } => Ok(default),
                Required::Mandatory | Required::Omittable { .. } => {
                    Err(ConfigRejection::Missing(name))
                }
            },
        }
    }

    pub(crate) fn read<K: SlotKind>(
        &self,
        fields: &mut Fields<'_>,
        slot: &Slot<K>,
    ) -> Result<K::Out, ConfigRejection> {
        let value = self.raw(fields, slot.name)?;
        slot.kind
            .decode(value)
            .map_err(|error| ConfigRejection::Slot {
                slot: slot.name,
                error,
            })
    }
}

/// Admission judges a fact when all the values it reads are available.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AdmissionPart {
    Commit,
    Activation,
}

impl AdmissionPart {
    pub(crate) fn judges(self, deferred: bool) -> bool {
        deferred == (self == Self::Activation)
    }
}

/// Whether a reference supplies this path, an ancestor, or a descendant.
pub fn overlaps_reference(path: &ConfigPath, references: &[ConfigPath]) -> bool {
    references
        .iter()
        .any(|reference| path.starts_with(reference) || reference.starts_with(path))
}

/// Borrowed view of the registration-sealed create-input contract.
#[derive(Clone, Copy, Debug)]
pub struct CreateInputSchema<'a> {
    schema: &'a ConfigSchema,
    complete: &'a CompleteCreateInputFrame,
}

impl<'a> CreateInputSchema<'a> {
    pub fn slots(&self) -> impl ExactSizeIterator<Item = (&'a ConfigPath, &'a ConfigSlot)> + 'a {
        self.schema.iter()
    }

    fn children<'p>(
        &self,
        parent: &'p ConfigPath,
    ) -> impl Iterator<Item = (&'a ConfigPath, &'a ConfigSlot)> + 'p
    where
        'a: 'p,
    {
        self.schema
            .iter()
            .filter(move |(path, _)| path.depth() == parent.depth() + 1 && path.starts_with(parent))
    }

    #[must_use]
    pub fn relations(&self) -> &'a [CreateInputRelation] {
        &self.complete.relations
    }

    /// Registry-authored initial draft. Optional defaults are copied from the
    /// slots unless the registration preserves omission. Required containers open
    /// with their declared structure. Every mandatory slot with a present parent
    /// stays in `missing`, including slots with a starting value.
    /// A `StartsWhen` target carries its starting value in the relation instead
    /// of the slot projection's `start`, and leaves it out of the draft.
    /// Empty schemas retain the existing canonical `Null` config.
    #[must_use]
    pub(crate) fn draft(&self, requirements: &[crate::RequireRule]) -> CreateInputDraft {
        if self.schema.incomplete.slots.is_empty() {
            return CreateInputDraft {
                config: Value::Null,
                missing: Box::new([]),
            };
        }
        let mut missing = Vec::new();
        let grants =
            crate::capability_config::draft_policies(self.schema, requirements, &mut missing);
        let root = Value::object(grants.map(|value| (crate::capability_config::FIELD, value)))
            .expect("the initial config has at most one grant slot");
        let config = self.draft_object(&ConfigPath::root(), root, &mut missing);
        missing.sort();
        CreateInputDraft {
            config,
            missing: missing.into_boxed_slice(),
        }
    }

    fn draft_object(
        &self,
        parent: &ConfigPath,
        value: Value,
        missing: &mut Vec<ConfigPath>,
    ) -> Value {
        let Value::Object(object) = value else {
            return value;
        };
        let mut fields = object.into_map();
        for (path, slot) in self.children(parent) {
            let key = path.segments().last().unwrap().as_key().unwrap();
            if matches!(slot.required(), Required::Mandatory) {
                missing.push(path.clone());
            }
            let initial = fields.remove(key).or_else(|| {
                if self.relations().iter().any(|relation| {
                    matches!(relation, CreateInputRelation::StartsWhen { at, .. } if at == path)
                }) {
                    None
                } else {
                    slot.draft_value()
                }
            });
            if let Some(initial) = initial {
                fields.insert(key.to_owned(), self.draft_object(path, initial, missing));
            }
        }
        Value::object(fields).expect("draft object retains unique keys")
    }

    /// Admit and canonicalize one completed draft entirely through producer
    /// semantics. Unknown fields, missing mandatory slots, unary constraints,
    /// snippet parsing, and closed relation arms are all checked here.
    pub fn admit(&self, value: &Value) -> Result<AdmittedCreateConfig, CreateInputAdmissionError> {
        let mut missing = Vec::new();
        let value = self.admit_collecting(value, &[], AdmissionPart::Commit, &mut missing)?;
        CreateInputAdmissionError::finish_missing(missing)?;
        Ok(AdmittedCreateConfig { value })
    }

    pub(crate) fn admit_collecting(
        &self,
        value: &Value,
        references: &[ConfigPath],
        part: AdmissionPart,
        missing: &mut Vec<ConfigPath>,
    ) -> Result<Value, CreateInputAdmissionError> {
        let empty = Value::object([] as [(&str, Value); 0]).expect("empty config object");
        let value = if !references.is_empty() && value == &Value::Null {
            &empty
        } else {
            value
        };
        if self.schema.incomplete.slots.is_empty() {
            return match value {
                Value::Null => Ok(Value::Null),
                _ => Err(CreateInputAdmissionError::EmptySchemaRequiresNull),
            };
        }

        if part == AdmissionPart::Commit {
            self.schema.open(value)?;
        }

        let admitted = self.admit_object(&ConfigPath::root(), value, references, part, missing)?;

        for relation in &self.complete.relations {
            let overlaps = |path| overlaps_reference(path, references);
            if let CreateInputRelation::ForbiddenWhenPresent { at, present } = relation {
                let guaranteed = |path: &ConfigPath| {
                    config_contains(&admitted, path)
                        || references.iter().any(|reference| {
                            !reference.segments().is_empty() && reference.starts_with(path)
                        })
                };
                let violated = match part {
                    AdmissionPart::Commit => guaranteed(present) && guaranteed(at),
                    AdmissionPart::Activation => {
                        (overlaps(at) || overlaps(present))
                            && config_contains(&admitted, present)
                            && config_contains(&admitted, at)
                    }
                };
                if violated {
                    return Err(CreateInputAdmissionError::ForbiddenWhenPresent {
                        path: at.clone(),
                        present: present.clone(),
                    });
                }
                continue;
            }
            let deferred = match relation {
                CreateInputRelation::ForbiddenWhenPresent { .. } => unreachable!(),
                CreateInputRelation::RequiresValue {
                    at, other: present, ..
                } => overlaps(at) || overlaps(present),
                CreateInputRelation::UniqueObjectValues { at } => overlaps(at),
                CreateInputRelation::StartsWhen { .. } => false,
            };
            if !part.judges(deferred) {
                continue;
            }
            match relation {
                CreateInputRelation::ForbiddenWhenPresent { .. } => unreachable!(),
                CreateInputRelation::RequiresValue { at, other, value } => {
                    if config_contains(&admitted, at)
                        && config_at(&admitted, other.segments()).and_then(Value::as_str)
                            != Some(*value)
                    {
                        return Err(CreateInputAdmissionError::RequiresValue {
                            path: at.clone(),
                            other: other.clone(),
                            value,
                        });
                    }
                }
                CreateInputRelation::UniqueObjectValues { at } => {
                    let Some(object) =
                        config_at(&admitted, at.segments()).and_then(Value::as_object)
                    else {
                        continue;
                    };
                    let values = object.iter().collect::<Vec<_>>();
                    for (index, (name, value)) in values.iter().enumerate() {
                        if let Some((prior, _)) =
                            values[..index].iter().find(|(_, prior)| *prior == *value)
                        {
                            return Err(CreateInputAdmissionError::DuplicateObjectValue {
                                path: at.clone(),
                                first: (*prior).to_owned(),
                                second: (*name).to_owned(),
                            });
                        }
                    }
                }
                CreateInputRelation::StartsWhen { .. } => {}
            }
        }
        Ok(admitted)
    }

    fn admit_object(
        &self,
        parent: &ConfigPath,
        value: &Value,
        references: &[ConfigPath],
        part: AdmissionPart,
        missing: &mut Vec<ConfigPath>,
    ) -> Result<Value, CreateInputAdmissionError> {
        let Some(object) = value.as_object() else {
            return Ok(value.clone());
        };
        let mut admitted = object.clone().into_map();
        for (path, slot) in self.children(parent) {
            let supplied = references
                .iter()
                .any(|reference| path.starts_with(reference));
            let partial = !supplied
                && references
                    .iter()
                    .any(|reference| reference.starts_with(path));
            if !partial && !part.judges(supplied) {
                continue;
            }
            let key = path.segments().last().unwrap().as_key().unwrap();
            let field = match admitted.get(key) {
                Some(value) => value.clone(),
                None if partial => Value::object([] as [(&str, Value); 0]).expect("empty object"),
                None => match slot.required() {
                    Required::Mandatory => {
                        missing.push(path.clone());
                        continue;
                    }
                    Required::Omittable { .. } => continue,
                    Required::Optional { .. } if slot.preserve_omission => continue,
                    Required::Optional { default } => default.clone(),
                },
            };
            if partial && part == AdmissionPart::Commit && field.as_object().is_none() {
                return Err(CreateInputAdmissionError::outside_space(path.clone()));
            }
            let field = self.admit_object(path, &field, references, part, missing)?;
            let space = slot.space();
            let accepted = match (space.shape(), field.as_object()) {
                (
                    Shape::Object {
                        fields,
                        open: false,
                    },
                    Some(object),
                ) if part.judges(supplied)
                    && object.iter().any(|(key, _)| {
                        !fields
                            .as_slice()
                            .iter()
                            .any(|(name, _)| name.as_str() == key)
                    }) =>
                {
                    Ok(false)
                }
                _ if partial && part == AdmissionPart::Commit => {
                    admitted.insert(key.to_owned(), field);
                    continue;
                }
                (Shape::Object { open: false, .. }, Some(_)) => space.accepts_constraint(&field),
                _ => space.accepts(&field),
            };
            match accepted {
                Ok(true) => {}
                Ok(false) => {
                    return Err(CreateInputAdmissionError::OutsideSpace {
                        path: path.clone(),
                        space: Some(slot.space().clone()),
                    });
                }
                Err(dependency) => {
                    return Err(CreateInputAdmissionError::UnresolvedConstraint {
                        path: path.clone(),
                        dependency,
                    });
                }
            }
            if let Some(snippet) = slot.snippet() {
                let bindings = snippet
                    .inlets()
                    .iter()
                    .map(|inlet| inlet.as_str().to_owned())
                    .chain(
                        snippet
                            .mode()
                            .implicit_bindings()
                            .iter()
                            .map(|name| (*name).to_owned()),
                    )
                    .collect::<BTreeSet<_>>();
                circular_expr::snippet::from_config_value(&field, &bindings, snippet.mode())
                    .map_err(|error| CreateInputAdmissionError::Snippet {
                        path: path.clone(),
                        detail: error.to_string(),
                    })?;
            }
            admitted.insert(key.to_owned(), field);
        }
        Ok(Value::object(admitted).expect("sealed config keys are unique"))
    }
}

fn config_contains(config: &Value, path: &ConfigPath) -> bool {
    config_at(config, path.segments()).is_some()
}

pub(crate) fn config_at<'v>(mut value: &'v Value, path: &[Segment]) -> Option<&'v Value> {
    for segment in path {
        value = match segment {
            Segment::Key(key) => value.as_object()?.get(key)?,
            Segment::Index(index) => value.as_array()?.get(usize::try_from(*index).ok()?)?,
        };
    }
    Some(value)
}

#[derive(Clone, Debug, PartialEq)]
pub struct CreateInputDraft {
    config: Value,
    missing: Box<[ConfigPath]>,
}

impl CreateInputDraft {
    #[must_use]
    pub const fn config(&self) -> &Value {
        &self.config
    }

    #[must_use]
    pub const fn missing(&self) -> &[ConfigPath] {
        &self.missing
    }

    #[must_use]
    pub const fn is_complete(&self) -> bool {
        self.missing.is_empty()
    }
}

/// Config value carrying proof that the sealed registry admission accepted it.
#[derive(Clone, Debug, PartialEq)]
pub struct AdmittedCreateConfig {
    value: Value,
}

impl AdmittedCreateConfig {
    #[must_use]
    pub const fn value(&self) -> &Value {
        &self.value
    }

    #[must_use]
    pub fn into_value(self) -> Value {
        self.value
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CreateInputUnavailable {
    stop_line: Option<&'static str>,
}

impl CreateInputUnavailable {
    #[must_use]
    pub const fn stop_line(self) -> Option<&'static str> {
        self.stop_line
    }
}

impl fmt::Display for CreateInputUnavailable {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(
            "registration ConfigSchema has no sealed complete create-input admission contract",
        )?;
        if let Some(stop_line) = self.stop_line {
            write!(formatter, ": {stop_line}")?;
        }
        Ok(())
    }
}

impl Error for CreateInputUnavailable {}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CreateInputSealError {
    DuplicatePath(DuplicateConfigPath),
    UnsupportedPath(ConfigPath),
    MissingFieldText(ConfigPath),
    InvalidFieldStart(ConfigPath),
    DuplicateSnippetInlet { path: ConfigPath, inlet: String },
    Unary(ConfigUnaryReadinessError),
    Suppression(SuppressionAdmissionError),
    DuplicateRelation(ConfigPath),
    MissingRelationTarget(ConfigPath),
    RelationTargetNotObject(ConfigPath),
    InvalidStartsWhen(ConfigPath),
}

impl fmt::Display for CreateInputSealError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicatePath(error) => error.fmt(formatter),
            Self::UnsupportedPath(path) => write!(
                formatter,
                "create-input slots must be top-level keys and field annotations must match a closed object field and its shape, got {path}"
            ),
            Self::MissingFieldText(path) => write!(
                formatter,
                "create-input field {path} needs a label and description"
            ),
            Self::InvalidFieldStart(path) => write!(
                formatter,
                "create-input field {path} has a start outside its space"
            ),
            Self::DuplicateSnippetInlet { path, inlet } => write!(
                formatter,
                "create-input snippet at {path} repeats inlet {inlet:?}"
            ),
            Self::Unary(error) => error.fmt(formatter),
            Self::Suppression(error) => error.fmt(formatter),
            Self::DuplicateRelation(path) => {
                write!(formatter, "create-input relation repeats target {path}")
            }
            Self::MissingRelationTarget(path) => {
                write!(formatter, "create-input relation target {path} has no slot")
            }
            Self::RelationTargetNotObject(path) => write!(
                formatter,
                "create-input unique-values target {path} is not an object"
            ),
            Self::InvalidStartsWhen(path) => write!(
                formatter,
                "create-input start relation at {path} needs a start value at its target, a condition slot the draft leaves empty, and one condition per target"
            ),
        }
    }
}

impl Error for CreateInputSealError {}

/// At least one mandatory config input is absent, in config-path order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MissingPaths {
    pub first: ConfigPath,
    pub rest: Vec<ConfigPath>,
}

impl From<ConfigPath> for MissingPaths {
    fn from(first: ConfigPath) -> Self {
        Self {
            first,
            rest: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CreateInputAdmissionError {
    EmptySchemaRequiresNull,
    RootNotObject,
    UnknownField {
        key: String,
        registered: Vec<String>,
    },
    MissingMandatory(MissingPaths),
    OutsideSpace {
        path: ConfigPath,
        space: Option<ConfigSpace>,
    },
    UnresolvedConstraint {
        path: ConfigPath,
        dependency: UnresolvedConfigConstraint,
    },
    Snippet {
        path: ConfigPath,
        detail: String,
    },
    DuplicateObjectValue {
        path: ConfigPath,
        first: String,
        second: String,
    },
    ForbiddenWhenPresent {
        path: ConfigPath,
        present: ConfigPath,
    },
    RequiresValue {
        path: ConfigPath,
        other: ConfigPath,
        value: &'static str,
    },
}

impl fmt::Display for CreateInputAdmissionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptySchemaRequiresNull => {
                formatter.write_str("config must be Null when the actor has no config fields")
            }
            Self::RootNotObject => {
                formatter.write_str("config must be an object for this create-input schema")
            }
            Self::UnknownField { key, registered } => {
                fmt_unknown_config_field(formatter, key, registered)
            }
            Self::ForbiddenWhenPresent { path, present } => write!(
                formatter,
                "config cannot include {path} when {present} is present"
            ),
            Self::RequiresValue { path, other, value } => {
                let name = |path: &ConfigPath| {
                    top_level_key(path).map_or_else(|| path.to_string(), str::to_owned)
                };
                write!(
                    formatter,
                    "config field {} requires {} to be set to {}",
                    Quoted(&name(path)),
                    name(other),
                    Quoted(value)
                )
            }
            Self::MissingMandatory(paths) => {
                write!(
                    formatter,
                    "required config field {} is missing",
                    paths.first
                )
            }
            Self::OutsideSpace { path, space } => {
                write!(
                    formatter,
                    "config field {path} has a value that is not allowed"
                )?;
                match space {
                    Some(space) => write!(formatter, "; {}", space.allowed()),
                    None => Ok(()),
                }
            }
            Self::UnresolvedConstraint { path, dependency } => write!(
                formatter,
                "cannot validate config field {path} because its constraint depends on {dependency}"
            ),
            Self::Snippet { path, detail } => {
                let detail = detail.strip_prefix("ConfigRejected: ").unwrap_or(detail);
                write!(formatter, "config snippet {path} was rejected: {detail}")
            }
            Self::DuplicateObjectValue {
                path,
                first,
                second,
            } => write!(
                formatter,
                "config object {path} maps {} and {} to the same value",
                Quoted(first),
                Quoted(second)
            ),
        }
    }
}

impl Error for CreateInputAdmissionError {}

impl CreateInputAdmissionError {
    pub(crate) fn collect_missing(self, missing: &mut Vec<ConfigPath>) -> Result<(), Self> {
        match self {
            Self::MissingMandatory(paths) => {
                missing.push(paths.first);
                missing.extend(paths.rest);
                Ok(())
            }
            error => Err(error),
        }
    }

    pub(crate) fn finish_missing(mut missing: Vec<ConfigPath>) -> Result<(), Self> {
        missing.sort();
        missing.dedup();
        let mut paths = missing.into_iter();
        match paths.next() {
            Some(first) => Err(Self::MissingMandatory(MissingPaths {
                first,
                rest: paths.collect(),
            })),
            None => Ok(()),
        }
    }

    #[must_use]
    pub const fn outside_space(path: ConfigPath) -> Self {
        Self::OutsideSpace { path, space: None }
    }
}

impl From<ConfigRejection> for CreateInputAdmissionError {
    fn from(rejection: ConfigRejection) -> Self {
        let path = |slot: &str| ConfigPath::root().join_key(slot);
        match rejection {
            ConfigRejection::NotObject(_) => Self::RootNotObject,
            ConfigRejection::Unknown { key, registered } => Self::UnknownField { key, registered },
            ConfigRejection::Missing(slot) => Self::MissingMandatory(path(slot).into()),
            ConfigRejection::Slot { slot, .. } => Self::outside_space(path(slot)),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DuplicateConfigPath {
    path: ConfigPath,
}

impl DuplicateConfigPath {
    #[must_use]
    pub const fn path(&self) -> &ConfigPath {
        &self.path
    }
}

impl fmt::Display for DuplicateConfigPath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "duplicate config path {}", self.path)
    }
}

impl Error for DuplicateConfigPath {}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConfigUnaryReadinessError {
    path: ConfigPath,
    dependency: UnresolvedConfigConstraint,
}

impl ConfigUnaryReadinessError {
    #[must_use]
    pub const fn path(&self) -> &ConfigPath {
        &self.path
    }

    #[must_use]
    pub const fn dependency(&self) -> UnresolvedConfigConstraint {
        self.dependency
    }
}

impl fmt::Display for ConfigUnaryReadinessError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "config slot {} has unresolved unary dependency: {}",
            self.path, self.dependency
        )
    }
}

impl Error for ConfigUnaryReadinessError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.dependency)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SuppressionAdmissionError {
    MissingConfigPath { reason: Name, path: ConfigPath },
    TargetConstraintMismatch { reason: Name, path: ConfigPath },
    TargetHasSnippet { reason: Name, path: ConfigPath },
}

impl SuppressionAdmissionError {
    #[must_use]
    pub const fn reason(&self) -> &Name {
        match self {
            Self::MissingConfigPath { reason, .. }
            | Self::TargetConstraintMismatch { reason, .. }
            | Self::TargetHasSnippet { reason, .. } => reason,
        }
    }

    #[must_use]
    pub const fn path(&self) -> &ConfigPath {
        match self {
            Self::MissingConfigPath { path, .. }
            | Self::TargetConstraintMismatch { path, .. }
            | Self::TargetHasSnippet { path, .. } => path,
        }
    }

    #[must_use]
    pub const fn unresolved_dependency(&self) -> Option<UnresolvedConfigConstraint> {
        match self {
            Self::MissingConfigPath { .. }
            | Self::TargetConstraintMismatch { .. }
            | Self::TargetHasSnippet { .. } => None,
        }
    }
}

impl fmt::Display for SuppressionAdmissionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingConfigPath { reason, path } => write!(
                formatter,
                "suppression reason `{reason}` refers to missing config path {path}"
            ),
            Self::TargetConstraintMismatch { reason, path } => write!(
                formatter,
                "suppression reason `{reason}` requires ExactPayloadPath at config path {path}"
            ),
            Self::TargetHasSnippet { reason, path } => write!(
                formatter,
                "suppression reason `{reason}` cannot use snippet config path {path}"
            ),
        }
    }
}

impl Error for SuppressionAdmissionError {}

#[cfg(test)]
mod tests {
    use super::*;
    use circular_expr::Segment;

    fn number_space(constraint: ConfigConstraint) -> ConfigSpace {
        let shape = constraint
            .required_base_shape()
            .expect("a numeric constraint requires a shape");
        ConfigSpace::try_new(Shape::Base(shape), constraint)
            .expect("test constraint is an executable number constraint")
    }

    fn mandatory_slot() -> ConfigSlot {
        mandatory_slot_in(
            ConfigSpace::unconstrained(Shape::Base(BaseShape::String)),
            None,
        )
    }

    fn mandatory_slot_in(space: ConfigSpace, snippet: Option<SnippetSlot>) -> ConfigSlot {
        ConfigSlot::try_new(space, Required::Mandatory, snippet)
            .expect("mandatory slot has no default to reject")
    }

    #[test]
    fn nested_slots_seal_only_at_matching_parent_object_fields() {
        let parent = ConfigPath::root().join_key("connection");
        let child = parent.clone().join_key("name");
        let shape = Shape::Object {
            fields: crate::types::FieldMap::try_new(vec![(
                Name::from_static("name"),
                Shape::Base(BaseShape::String),
            )])
            .unwrap(),
            open: false,
        };
        let object = mandatory_slot_in(ConfigSpace::unconstrained(shape), None);
        let text = || FieldAnnotation::new("Name", "The connection name.");
        for roots in [vec![], vec![(parent.clone(), mandatory_slot())]] {
            assert!(matches!(
                ConfigSchema::try_from_create_parts(roots, [(child.clone(), text())], [], None),
                Err(CreateInputSealError::UnsupportedPath(path)) if path == child
            ));
        }
        for unsupported in [
            parent.clone().join_key("unknown"),
            parent.clone().join_index(0),
        ] {
            assert!(matches!(
                ConfigSchema::try_from_create_parts(
                    [(parent.clone(), object.clone())],
                    [(child.clone(), text()), (unsupported.clone(), text())], [], None
                ),
                Err(CreateInputSealError::UnsupportedPath(path)) if path == unsupported
            ));
        }
        assert!(matches!(
            ConfigSchema::try_from_create_parts(
                [(parent.clone(), object.clone())], [], [], None
            ),
            Err(CreateInputSealError::MissingFieldText(path)) if path == child
        ));
        assert!(matches!(
            ConfigSchema::try_from_create_parts(
                [(parent.clone(), object.clone())],
                [(child.clone(), text().constrained_by(PositiveCount.space()))], [], None
            ),
            Err(CreateInputSealError::UnsupportedPath(path)) if path == child
        ));
        assert!(
            ConfigSchema::try_from_create_parts([(parent, object)], [(child, text())], [], None)
                .is_ok()
        );
    }

    #[test]
    fn nested_requirements_and_drafts_apply_only_inside_present_objects() {
        let parent = ConfigPath::root().join_key("connection");
        let child = parent.clone().join_key("name");
        let shape = Shape::Object {
            fields: crate::types::FieldMap::try_new(vec![(
                Name::from_static("name"),
                Shape::Base(BaseShape::String),
            )])
            .unwrap(),
            open: false,
        };
        let text = || FieldAnnotation::new("Name", "The connection name.");
        let schema: ConfigSchema = ConfigSchema::try_from_create_parts(
            [(
                parent.clone(),
                ConfigSlot::try_new(
                    ConfigSpace::unconstrained(shape.clone()),
                    Required::Omittable { absent: None },
                    None,
                )
                .unwrap(),
            )],
            [(
                child.clone(),
                text().starting_at(Value::string("suggested")),
            )],
            [],
            None,
        )
        .unwrap()
        .into();
        let input = schema.create_inputs().unwrap();
        let empty = Value::object([] as [(String, Value); 0]).unwrap();
        assert_eq!(input.draft(&[]).config(), &empty);
        assert!(input.draft(&[]).missing().is_empty());
        assert_eq!(input.admit(&empty).unwrap().value(), &empty);
        assert_eq!(
            input.admit(
                &Value::object([(
                    "connection",
                    Value::object([] as [(String, Value); 0]).unwrap()
                )])
                .unwrap()
            ),
            Err(CreateInputAdmissionError::MissingMandatory(
                child.clone().into()
            ))
        );
        let authored = Value::object([(
            "connection",
            Value::object([("name", Value::string("team"))]).unwrap(),
        )])
        .unwrap();
        assert_eq!(input.admit(&authored).unwrap().value(), &authored);

        let present: ConfigSchema = ConfigSchema::try_from_create_parts(
            [(
                parent.clone(),
                mandatory_slot_in(ConfigSpace::unconstrained(shape), None),
            )],
            [(child.clone(), text().starting_at(Value::string("team")))],
            [],
            None,
        )
        .unwrap()
        .into();
        assert_eq!(
            present.create_inputs().unwrap().draft(&[]).missing(),
            &[parent, child]
        );
        assert_eq!(
            present.create_inputs().unwrap().draft(&[]).config(),
            &authored
        );
    }

    #[test]
    fn payload_root_is_the_empty_exact_path_and_fixed_preserves_segments() {
        let whole = PayloadRoot::path();
        assert!(whole.segments().is_empty());

        let selected = PayloadRoot::path().join_key("items").join_index(2_u64);
        let target = CompareTarget::Fixed(selected.clone());
        assert_eq!(target, CompareTarget::Fixed(selected));
    }

    #[test]
    fn integer_bounds_only_reject_negatives_now_that_the_width_is_integral() {
        assert_eq!(IntegerBound::try_new(-1), Err(IntegerBoundError::Negative));
        assert_eq!(IntegerBound::try_new(0).unwrap().get(), 0);
        assert_eq!(IntegerBound::try_new(9).unwrap().get(), 9);
    }

    #[test]
    fn decode_errors_preserve_each_family_failure() {
        let interval = ConfigConstraint::Interval(IntervalDomain::NonZeroMilliseconds);
        assert_eq!(
            interval.judge(&Value::float(1.0)),
            Err(ConfigDecodeError::IntervalKind {
                actual: ValueKind::Float
            })
        );
        assert_eq!(
            interval.judge(&Value::Int(-1)),
            Err(ConfigDecodeError::NegativeInterval { actual: -1 })
        );
        assert_eq!(
            interval.judge(&Value::UInt(0)),
            Err(ConfigDecodeError::ZeroInterval)
        );

        let count = ConfigConstraint::IntegerCount(
            IntegerCount::try_new(IntegerMinimum::One, Some(IntegerBound::try_new(3).unwrap()))
                .unwrap(),
        );
        assert_eq!(
            count.judge(&Value::UInt(2)),
            Err(ConfigDecodeError::CountKind {
                actual: ValueKind::UInt
            })
        );
        assert_eq!(
            count.judge(&Value::Int(0)),
            Err(ConfigDecodeError::CountBelowMinimum {
                actual: 0,
                minimum: 1
            })
        );
        assert_eq!(
            count.judge(&Value::Int(4)),
            Err(ConfigDecodeError::CountAboveMaximum {
                actual: 4,
                maximum: 3
            })
        );

        assert_eq!(
            ConfigConstraint::FiniteNumber.judge(&Value::Int(1)),
            Err(ConfigDecodeError::FiniteKind {
                actual: ValueKind::Int
            })
        );
        assert_eq!(
            ConfigConstraint::FiniteNumber.judge(&Value::float(f64::INFINITY)),
            Err(ConfigDecodeError::NonFinite {
                actual: FloatValue::new(f64::INFINITY)
            })
        );
        assert_eq!(
            ConfigConstraint::ClosedUnitInterval.judge(&Value::Int(1)),
            Err(ConfigDecodeError::UnitIntervalKind {
                actual: ValueKind::Int
            })
        );
        assert_eq!(
            ConfigConstraint::ClosedUnitInterval.judge(&Value::float(f64::NAN)),
            Err(ConfigDecodeError::NonFiniteUnitInterval {
                actual: FloatValue::new(f64::NAN)
            })
        );
        assert_eq!(
            ConfigConstraint::ClosedUnitInterval.judge(&Value::float(1.5)),
            Err(ConfigDecodeError::OutsideUnitInterval {
                actual: FloatValue::new(1.5)
            })
        );

        let tags = ConfigConstraint::ClosedTags(ClosedTags::try_from_members(["red"]).unwrap());
        assert_eq!(
            tags.judge(&Value::Bool(true)),
            Err(ConfigDecodeError::TagKind {
                actual: ValueKind::Bool
            })
        );
        assert_eq!(
            tags.judge(&Value::string("blue")),
            Err(ConfigDecodeError::UnknownTag {
                actual: "blue".to_owned(),
                allowed: vec!["red".to_owned()],
            })
        );

        let label = ConfigConstraint::CanonicalText(TextDomain::Label);
        assert_eq!(
            label.judge(&Value::Bool(true)),
            Err(ConfigDecodeError::CanonicalTextKind {
                domain: TextDomain::Label,
                actual: ValueKind::Bool
            })
        );
        assert_eq!(
            label.judge(&Value::string("")),
            Err(ConfigDecodeError::InvalidLabel {
                actual: String::new(),
                source: DisplayTextError::EmptyLabel
            })
        );

        assert!(matches!(
            ConfigConstraint::CanonicalTypeExpr.judge(&Value::string("Stream(String)")),
            Err(ConfigDecodeError::InvalidTypeExpr(_))
        ));
        let variable = circular_protocol::port_type::encode_port_flow(
            &circular_protocol::port_type::PortFlow::Stream(
                circular_protocol::port_type::PortShape::Variable("T".to_owned()),
            ),
        )
        .unwrap();
        assert_eq!(
            ConfigConstraint::CanonicalTypeExpr.judge(&variable),
            Err(ConfigDecodeError::NonGroundTypeExpr)
        );
        assert_eq!(
            ConfigConstraint::ExactPayloadPath.judge(&Value::string("items[2]")),
            Err(ConfigDecodeError::PayloadPath(
                PayloadPathError::NotAnArray {
                    got: ValueKind::String
                }
            ))
        );
        assert_eq!(
            ConfigConstraint::CanonicalText(TextDomain::Name).judge(&Value::string("name")),
            Err(ConfigDecodeError::Unresolved(
                UnresolvedConfigConstraint::NameParser
            ))
        );
    }

    #[test]
    fn integer_count_rejects_maximum_below_minimum() {
        let zero = IntegerBound::try_new(0).unwrap();
        let error = IntegerCount::try_new(IntegerMinimum::One, Some(zero))
            .expect_err("maximum zero is below minimum one");
        assert_eq!(error.minimum(), IntegerMinimum::One);
        assert_eq!(error.maximum(), zero);
    }

    #[test]
    fn unbounded_integer_count_accepts_every_nonnegative_integer() {
        let count = IntegerCount::try_new(IntegerMinimum::Zero, None).unwrap();
        let constraint = ConfigConstraint::IntegerCount(count);

        for accepted in [0, 1, i64::MAX] {
            assert_eq!(constraint.accepts_value(&Value::Int(accepted)), Ok(true));
        }
        assert_eq!(constraint.accepts_value(&Value::Int(-1)), Ok(false));
        assert_eq!(constraint.accepts_value(&Value::float(1.0)), Ok(false));
    }

    #[test]
    fn closed_tags_reject_empty_and_duplicates_and_iterate_in_utf8_order() {
        assert_eq!(
            ClosedTags::try_from_members(std::iter::empty::<String>()),
            Err(ClosedTagsError::Empty)
        );
        assert_eq!(
            ClosedTags::try_from_members(["alpha", "beta", "alpha"]),
            Err(ClosedTagsError::DuplicateMember("alpha".into()))
        );

        let tags = ClosedTags::try_from_members(["z", "a", "é"]).unwrap();
        assert_eq!(tags.iter().collect::<Vec<_>>(), ["a", "z", "é"]);
        assert_eq!(tags.len(), 3);
        assert!(!tags.is_empty());

        let constraint = ConfigConstraint::ClosedTags(tags);
        assert_eq!(
            constraint.accepts_value(&Value::String("z".into())),
            Ok(true)
        );
        assert_eq!(
            constraint.accepts_value(&Value::String("Z".into())),
            Ok(false)
        );
        assert_eq!(constraint.accepts_value(&Value::float(0.0)), Ok(false));
    }

    #[test]
    fn canonical_label_delegates_to_the_existing_label_constructor() {
        let constraint = ConfigConstraint::CanonicalText(TextDomain::Label);
        for accepted in ["label", "label with spaces"] {
            assert_eq!(
                constraint.accepts_value(&Value::String(accepted.into())),
                Ok(true)
            );
        }
        for rejected in ["", " leading", "trailing ", "two\nlines", "two\rlines"] {
            assert_eq!(
                constraint.accepts_value(&Value::String(rejected.into())),
                Ok(false)
            );
        }
        assert_eq!(constraint.accepts_value(&Value::Bool(true)), Ok(false));
    }

    #[test]
    fn canonical_agent_harness_name_delegates_to_the_runtime_wrapper() {
        let constraint = ConfigConstraint::CanonicalText(TextDomain::AgentHarnessName);
        assert_eq!(constraint.unresolved_dependency(), None);
        for text in ["unregistered-harness", " ", " leading", "two\nlines"] {
            assert_eq!(
                HarnessName.decode(&Value::String(text.into())),
                Ok(AgentHarnessName::try_from_normalized(text).unwrap())
            );
            assert_eq!(constraint.judge(&Value::String(text.into())), Ok(()));
        }
        assert_eq!(
            constraint.judge(&Value::String(String::new())),
            Err(ConfigDecodeError::InvalidAgentHarnessName(EmptyAgentName))
        );
        assert_eq!(constraint.accepts_value(&Value::Bool(true)), Ok(false));
    }

    #[test]
    fn every_parser_or_value_encoding_stop_line_is_explicitly_unresolved() {
        let pending_text = [
            (TextDomain::Name, UnresolvedConfigConstraint::NameParser),
            (
                TextDomain::ToolName,
                UnresolvedConfigConstraint::ToolNameParser,
            ),
            (
                TextDomain::ModelProviderName,
                UnresolvedConfigConstraint::ModelProviderNameParser,
            ),
            (
                TextDomain::ModelName,
                UnresolvedConfigConstraint::ModelNameParser,
            ),
        ];
        for (domain, unresolved) in pending_text {
            let constraint = ConfigConstraint::CanonicalText(domain);
            assert_eq!(
                constraint.accepts_value(&Value::String("candidate".into())),
                Err(unresolved)
            );
            let space = ConfigSpace::try_new(Shape::Base(BaseShape::String), constraint)
                .expect("pending canonical text remains a typed String carrier");
            assert_eq!(space.unary_readiness(), Err(unresolved));
            assert_eq!(
                space.accepts(&Value::String("candidate".into())),
                Err(unresolved)
            );
            assert_eq!(
                ConfigSlot::try_new(
                    space.clone(),
                    Required::Optional {
                        default: Value::String("candidate".into()),
                    },
                    None,
                ),
                Err(ConfigSlotError::DefaultConstraintUnresolved(unresolved))
            );
            mandatory_slot_in(space, None);
            assert_eq!(
                ConfigSpace::try_new(
                    Shape::Base(BaseShape::Float),
                    ConfigConstraint::CanonicalText(domain),
                ),
                Err(ConfigSpaceError::IncompatibleShape {
                    required: BaseShape::String,
                })
            );
        }

        let type_expr = ConfigConstraint::CanonicalTypeExpr;
        assert_eq!(
            type_expr.accepts_value(&Value::String("Number".into())),
            Ok(false)
        );
        let string_flow = circular_protocol::port_type::encode_port_flow(
            &circular_protocol::port_type::PortFlow::Stream(
                circular_protocol::port_type::PortShape::Base(BaseShape::String),
            ),
        )
        .expect("canonical String Flow");
        assert_eq!(type_expr.accepts_value(&string_flow), Ok(true));
        let variable = circular_protocol::port_type::encode_port_flow(
            &circular_protocol::port_type::PortFlow::Stream(
                circular_protocol::port_type::PortShape::Variable("T".to_owned()),
            ),
        )
        .expect("canonical variable Flow");
        assert_eq!(type_expr.accepts_value(&variable), Ok(false));
        let type_space = ConfigSpace::try_new(Shape::Any, type_expr)
            .expect("known type-expression carrier uses the protocol-owned closed codec");
        assert_eq!(type_space.unary_readiness(), Ok(()));
        mandatory_slot_in(type_space, None);

        let path_space =
            ConfigSpace::try_new(Shape::Any, ConfigConstraint::ExactPayloadPath).unwrap();
        assert_eq!(path_space.unary_readiness(), Ok(()));
    }

    #[test]
    fn payload_paths_decode_from_segment_arrays() {
        let root = payload_path_from_value(&Value::Array(Vec::new())).expect("empty array decodes");
        assert!(root.is_root(), "an empty path selects the whole payload");

        let path = payload_path_from_value(&Value::array([
            Value::string("items"),
            Value::int(2),
            Value::string("name"),
        ]))
        .expect("a path can mix keys and indices");
        assert_eq!(
            path.segments(),
            [
                Segment::key("items"),
                Segment::index(2),
                Segment::key("name"),
            ]
        );
    }

    #[test]
    fn the_kind_of_a_segment_is_the_discriminator() {
        let as_key = payload_path_from_value(&Value::array([Value::string("0")])).unwrap();
        let as_index = payload_path_from_value(&Value::array([Value::int(0)])).unwrap();

        assert_ne!(as_key, as_index);
        assert_eq!(as_key.segments(), [Segment::key("0")]);
        assert_eq!(as_index.segments(), [Segment::index(0)]);
    }

    #[test]
    fn the_constraint_agrees_with_the_decoder() {
        let constraint = ConfigConstraint::ExactPayloadPath;
        for accepted in [
            Value::Array(Vec::new()),
            Value::array([Value::string("a")]),
            Value::array([Value::int(0)]),
        ] {
            assert_eq!(
                constraint.accepts_value(&accepted),
                Ok(true),
                "{accepted:?}"
            );
        }
        for rejected in [
            Value::string("a.b"),
            Value::Null,
            Value::array([Value::int(-1)]),
        ] {
            assert_eq!(
                constraint.accepts_value(&rejected),
                Ok(false),
                "{rejected:?}"
            );
        }
    }

    #[test]
    fn config_space_rejects_constraint_shape_mismatches_and_accepts_any_shape() {
        let tags = || ClosedTags::try_from_members(["one"]).unwrap();
        assert_eq!(
            ConfigSpace::try_new(
                Shape::Base(BaseShape::String),
                ConfigConstraint::FiniteNumber,
            ),
            Err(ConfigSpaceError::IncompatibleShape {
                required: BaseShape::Float,
            })
        );
        assert_eq!(
            ConfigSpace::try_new(
                Shape::Base(BaseShape::Float),
                ConfigConstraint::ClosedTags(tags()),
            ),
            Err(ConfigSpaceError::IncompatibleShape {
                required: BaseShape::String,
            })
        );
        assert_eq!(
            ConfigSpace::try_new(
                Shape::Array(Box::new(Shape::Any)),
                ConfigConstraint::ClosedTags(tags()),
            ),
            Err(ConfigSpaceError::IncompatibleShape {
                required: BaseShape::String,
            })
        );

        let any = ConfigSpace::try_new(Shape::Any, ConfigConstraint::FiniteNumber).unwrap();
        assert_eq!(any.accepts(&Value::float(1.0)), Ok(true));
        assert_eq!(any.accepts(&Value::String("1".into())), Ok(false));
    }

    #[test]
    fn confirmed_unary_readiness_reports_the_first_exact_path_and_dependency() {
        let ready_path = ConfigPath::root().join_key("a_ready");
        let pending_path = ConfigPath::root().join_key("b_pending");
        let pending_space = ConfigSpace::try_new(
            Shape::Base(BaseShape::String),
            ConfigConstraint::CanonicalText(TextDomain::Name),
        )
        .expect("pending Name parser remains a typed carrier");
        let schema = ConfigSchema::try_from_parts(
            [
                (ready_path, mandatory_slot()),
                (pending_path.clone(), mandatory_slot_in(pending_space, None)),
            ],
            None,
        )
        .unwrap();

        let error = schema
            .confirmed_unary_readiness()
            .expect_err("Name parser is intentionally unresolved");
        assert_eq!(error.path(), &pending_path);
        assert_eq!(error.dependency(), UnresolvedConfigConstraint::NameParser);

        let ready = ConfigSchema::try_from_parts(
            [(ConfigPath::root().join_key("ready"), mandatory_slot())],
            None,
        )
        .unwrap();
        assert_eq!(ready.confirmed_unary_readiness(), Ok(()));
    }

    #[test]
    fn optional_defaults_must_pass_shape_and_constraint() {
        let bool_space = ConfigSpace::unconstrained(Shape::Base(BaseShape::Bool));
        assert!(
            ConfigSlot::try_new(
                bool_space.clone(),
                Required::Optional {
                    default: Value::Bool(false),
                },
                None,
            )
            .is_ok()
        );
        assert_eq!(
            ConfigSlot::try_new(
                bool_space,
                Required::Optional {
                    default: Value::float(0.0),
                },
                None,
            ),
            Err(ConfigSlotError::DefaultOutsideSpace)
        );

        let unit = number_space(ConfigConstraint::ClosedUnitInterval);
        assert_eq!(
            ConfigSlot::try_new(
                unit,
                Required::Optional {
                    default: Value::float(2.0),
                },
                None,
            ),
            Err(ConfigSlotError::DefaultOutsideSpace)
        );
    }

    #[test]
    fn optional_snippet_defaults_fail_closed_until_the_canonical_parser_exists() {
        let snippet = SnippetSlot::new(
            EvalMode::Predicate,
            vec![PortId::try_new("event").unwrap()].into_boxed_slice(),
        );
        let error = ConfigSlot::try_new(
            ConfigSpace::unconstrained(Shape::Base(BaseShape::String)),
            Required::Optional {
                default: Value::String("true".into()),
            },
            Some(snippet.clone()),
        )
        .expect_err("snippet default cannot skip parser/mode/binding validation");
        assert_eq!(error, ConfigSlotError::SnippetDefaultValidationUnavailable);

        let mandatory = ConfigSlot::try_new(
            ConfigSpace::unconstrained(Shape::Base(BaseShape::String)),
            Required::Mandatory,
            Some(snippet.clone()),
        )
        .expect("mandatory snippet has no default to pre-validate");
        assert_eq!(mandatory.snippet(), Some(&snippet));
    }

    #[test]
    fn suppression_declaration_is_nonempty_unique_and_sorted_by_reason() {
        assert_eq!(
            SuppressDecl::try_from_entries(std::iter::empty()),
            Err(SuppressDeclError::Empty)
        );

        let duplicate = Name::from_static("unchanged");
        assert_eq!(
            SuppressDecl::try_from_entries([
                (duplicate.clone(), SuppressRule::NamedOnly),
                (
                    duplicate.clone(),
                    SuppressRule::Equal(CompareTarget::Fixed(PayloadRoot::path())),
                ),
            ]),
            Err(SuppressDeclError::DuplicateReason(duplicate))
        );

        let declaration = SuppressDecl::try_from_entries([
            (Name::from_static("z_reason"), SuppressRule::NamedOnly),
            (
                Name::from_static("a_reason"),
                SuppressRule::Equal(CompareTarget::Fixed(PayloadRoot::path())),
            ),
        ])
        .unwrap();
        assert_eq!(declaration.len(), 2);
        assert!(!declaration.is_empty());
        assert_eq!(
            declaration
                .iter()
                .map(|(reason, _)| reason.as_str())
                .collect::<Vec<_>>(),
            ["a_reason", "z_reason"]
        );
    }

    #[test]
    fn suppression_is_schema_level_and_exists_even_without_config_slots() {
        let declaration = SuppressDecl::try_from_entries([(
            Name::from_static("unchanged"),
            SuppressRule::Equal(CompareTarget::Fixed(PayloadRoot::path())),
        )])
        .unwrap();
        let schema = ConfigSchema::try_from_parts([], Some(declaration.clone())).unwrap();

        assert_eq!(schema.len(), 0);
        assert!(!schema.is_empty());
        assert_eq!(schema.suppress(), Some(&declaration));
        assert_eq!(schema.suppression_admission_status(), Ok(()));
    }

    #[test]
    fn from_config_suppression_is_admitted_now_that_the_decoder_exists() {
        let selector = ConfigPath::root().join_key("selector");
        let declaration = SuppressDecl::try_from_entries([(
            Name::from_static("unchanged"),
            SuppressRule::Equal(CompareTarget::FromConfig(selector.clone())),
        )])
        .unwrap();
        let selector_space = ConfigSpace::try_new(Shape::Any, ConfigConstraint::ExactPayloadPath)
            .expect("exact-path carrier is preserved before its Value decoder exists");
        let schema = ConfigSchema::try_from_parts(
            [(selector.clone(), mandatory_slot_in(selector_space, None))],
            Some(declaration.clone()),
        )
        .expect("incomplete frame preserves the confirmed FromConfig carrier");

        assert_eq!(schema.suppress(), Some(&declaration));
        assert_eq!(
            schema.suppression_admission_status(),
            Ok(()),
            "a FromConfig suppression that passes the three qualifications is approved"
        );
        let _ = selector;
    }

    #[test]
    fn from_config_suppression_checks_target_qualification_before_decoder_readiness() {
        let selector = ConfigPath::root().join_key("selector");
        let declaration = || {
            SuppressDecl::try_from_entries([(
                Name::from_static("unchanged"),
                SuppressRule::Equal(CompareTarget::FromConfig(selector.clone())),
            )])
            .unwrap()
        };

        let missing = ConfigSchema::try_from_parts([], Some(declaration())).unwrap();
        assert_eq!(
            missing.suppression_admission_status(),
            Err(SuppressionAdmissionError::MissingConfigPath {
                reason: Name::from_static("unchanged"),
                path: selector.clone(),
            })
        );

        let wrong_constraint = ConfigSchema::try_from_parts(
            [(selector.clone(), mandatory_slot())],
            Some(declaration()),
        )
        .unwrap();
        assert_eq!(
            wrong_constraint.suppression_admission_status(),
            Err(SuppressionAdmissionError::TargetConstraintMismatch {
                reason: Name::from_static("unchanged"),
                path: selector.clone(),
            })
        );

        let exact_space = ConfigSpace::try_new(Shape::Any, ConfigConstraint::ExactPayloadPath)
            .expect("exact-path carrier is preserved before its Value decoder exists");
        let snippet = SnippetSlot::new(EvalMode::Transform, Vec::new().into_boxed_slice());
        let snippet_target = ConfigSchema::try_from_parts(
            [(
                selector.clone(),
                mandatory_slot_in(exact_space, Some(snippet)),
            )],
            Some(declaration()),
        )
        .unwrap();
        assert_eq!(
            snippet_target.suppression_admission_status(),
            Err(SuppressionAdmissionError::TargetHasSnippet {
                reason: Name::from_static("unchanged"),
                path: selector,
            })
        );
    }

    #[test]
    fn duplicate_config_paths_are_rejected_instead_of_overwritten() {
        let path = ConfigPath::root().join_key("predicate");
        let error = ConfigSchema::try_from_parts(
            [
                (path.clone(), mandatory_slot()),
                (path.clone(), mandatory_slot()),
            ],
            None,
        )
        .expect_err("duplicate path must not be overwritten");

        assert_eq!(error, DuplicateConfigPath { path });
    }

    #[test]
    fn the_count_constraint_agrees_with_the_shape_layer_on_floats() {
        let counted = number_space(ConfigConstraint::IntegerCount(
            IntegerCount::try_new(IntegerMinimum::Zero, None)
                .expect("zero minimum with no maximum is a valid count"),
        ));

        assert_eq!(counted.accepts(&Value::int(64)), Ok(true));
        assert_eq!(counted.accepts(&Value::float(64.0)), Ok(false));
    }
}

pub fn config_rejection(
    actor: impl fmt::Display,
    path: &str,
    value: Option<&Value>,
    reason: impl fmt::Display,
) -> String {
    fn describe(path: &str, value: Option<&Value>, out: &mut Vec<String>) {
        match value {
            Some(Value::Object(object)) if !object.is_empty() => {
                for (key, value) in object.clone().into_map() {
                    describe(&format!("{path}{}", Segment::Key(key)), Some(&value), out);
                }
            }
            Some(Value::Array(items)) if !items.is_empty() => {
                for (index, value) in (0_u64..).zip(items.iter()) {
                    describe(
                        &format!("{path}{}", Segment::Index(index)),
                        Some(value),
                        out,
                    );
                }
            }
            Some(value) => out.push(format!("{path} = {}", spelling::ValueText(value))),
            None => out.push(format!("{path} = <missing>")),
        }
    }
    let mut context = Vec::new();
    describe(path, value, &mut context);
    let reason = reason.to_string();
    let reason = reason.strip_prefix("ConfigRejected: ").unwrap_or(&reason);
    format!(
        "ConfigRejected: actor `{actor}`; {}; {reason}",
        context.join("; ")
    )
}

impl CreateInputAdmissionError {
    pub fn path(&self) -> ConfigPath {
        match self {
            Self::UnknownField { key, .. } => ConfigPath::root().join_key(key.clone()),
            Self::ForbiddenWhenPresent { path, .. } | Self::RequiresValue { path, .. } => {
                path.clone()
            }
            Self::MissingMandatory(paths) => paths.first.clone(),
            Self::OutsideSpace { path, .. }
            | Self::UnresolvedConstraint { path, .. }
            | Self::Snippet { path, .. }
            | Self::DuplicateObjectValue { path, .. } => path.clone(),
            Self::EmptySchemaRequiresNull | Self::RootNotObject => ConfigPath::root(),
        }
    }

    pub fn rejection_message(&self, actor: &str, config: &Value) -> String {
        slot_rejection(actor, &self.path(), config, self)
    }
}

/// [`config_rejection`] for one refused slot of an authored `config`: the sentence names that
/// slot by its path and carries only the value standing there, `<missing>` when there is none.
pub fn slot_rejection(
    actor: impl fmt::Display,
    path: &ConfigPath,
    config: &Value,
    reason: impl fmt::Display,
) -> String {
    let value = config_at(config, path.segments());
    config_rejection(actor, &path.to_string(), value, reason)
}

