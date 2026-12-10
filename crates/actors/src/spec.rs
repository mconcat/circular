
use std::borrow::Cow;
use std::error::Error;
use std::fmt;

use circular_core::Value;
use circular_protocol::boundary_port::BoundaryPortDirection;

use crate::capabilities::{EffectDecl, EffectDeclaration, RequireRule, RequireRules};
use crate::config::ConfigSchema;
use crate::ports::{BoundaryPortRule, PortId, PortRule, Side};
use crate::registrations::RegistrationAuthority;
use crate::types::Flow;

/// An actor's private arrival port, absent from authoring and wire validation.
#[derive(Debug, PartialEq)]
pub struct RuntimeInlet {
    name: &'static str,
    flow: Flow,
}

impl RuntimeInlet {
    pub(crate) const fn new(name: &'static str, flow: Flow) -> Self {
        Self { name, flow }
    }

    pub const fn name(&self) -> &'static str {
        self.name
    }

    pub fn id(&self) -> PortId {
        PortId::try_new(self.name).expect("registration-authored runtime inlet")
    }

    pub const fn flow(&self) -> &Flow {
        &self.flow
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Label(Cow<'static, str>);

impl Label {
    pub fn try_from_static(value: &'static str) -> Result<Self, DisplayTextError> {
        validate_label(value)?;
        Ok(Self(Cow::Borrowed(value)))
    }

    pub fn try_from_owned(value: String) -> Result<Self, DisplayTextError> {
        validate_label(&value)?;
        Ok(Self(Cow::Owned(value)))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Description(Cow<'static, str>);

impl Description {
    #[must_use]
    pub const fn from_static(value: &'static str) -> Self {
        Self(Cow::Borrowed(value))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DisplayTextError {
    EmptyLabel,
    UntrimmedLabel,
    MultilineLabel,
}

impl fmt::Display for DisplayTextError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::EmptyLabel => "actor label must not be empty",
            Self::UntrimmedLabel => "actor label must not have surrounding whitespace",
            Self::MultilineLabel => "actor label must be one line",
        };
        formatter.write_str(message)
    }
}

impl Error for DisplayTextError {}

fn validate_label(value: &str) -> Result<(), DisplayTextError> {
    if value.is_empty() {
        return Err(DisplayTextError::EmptyLabel);
    }
    if value.trim() != value {
        return Err(DisplayTextError::UntrimmedLabel);
    }
    if value.contains('\n') || value.contains('\r') {
        return Err(DisplayTextError::MultilineLabel);
    }
    Ok(())
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Display {
    label: Label,
    description: Description,
}

impl Display {
    #[must_use]
    pub const fn label(&self) -> &Label {
        &self.label
    }

    #[must_use]
    pub const fn description(&self) -> &Description {
        &self.description
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FactoryArm {
    Actor,
    Source,
}

impl FactoryArm {
    #[must_use]
    pub const fn is_source(self) -> bool {
        matches!(self, Self::Source)
    }
}

#[derive(Debug)]
pub struct SpecSource<E: EffectDecl, C = crate::config::SealedConfigSchema> {
    label: Label,
    description: Description,
    ports: PortRule,
    runtime_inlets: &'static [RuntimeInlet],
    requires: RequireRules<E>,
    effect: E,
    config: C,
    boundary: Option<BoundaryPortRule>,
    /// Opaque type defaults; interpreted only by the SDK view-config interpreter.
    view_config: Option<Value>,
}

impl<E: EffectDecl, C> SpecSource<E, C> {
    #[must_use]
    #[allow(
        clippy::too_many_arguments,
        reason = "the seven data arguments are the exhaustive SpecSource fields; the eighth is the sealed registration authority"
    )]
    pub(crate) const fn new(
        _authority: &RegistrationAuthority,
        label: Label,
        description: Description,
        ports: PortRule,
        requires: RequireRules<E>,
        effect: E,
        config: C,
    ) -> Self {
        Self {
            label,
            description,
            ports,
            runtime_inlets: &[],
            requires,
            effect,
            config,
            boundary: None,
            view_config: None,
        }
    }

    pub(crate) fn with_runtime_inlets(mut self, inlets: &'static [RuntimeInlet]) -> Self {
        self.runtime_inlets = inlets;
        self
    }

    /// Attach the one registration-authored pipeline-boundary contract.
    pub(crate) fn with_boundary(mut self, boundary: BoundaryPortRule) -> Self {
        assert!(
            self.boundary.is_none(),
            "boundary contract is assigned once"
        );
        self.boundary = Some(boundary);
        self
    }

    pub(crate) fn with_view_config(mut self, view_config: Value) -> Self {
        assert!(
            self.view_config.is_none(),
            "view defaults are assigned once"
        );
        self.view_config = Some(view_config);
        self
    }

    pub(crate) fn derive(self, factory: FactoryArm, _authority: &RegistrationAuthority) -> ActorSpec
    where
        C: Into<ConfigSchema>,
    {
        ActorSpec {
            display: Display {
                label: self.label,
                description: self.description,
            },
            ports: self.ports,
            runtime_inlets: self.runtime_inlets,
            requires: self.requires.into_boxed(),
            effect: self.effect.into_declaration(),
            is_source: factory.is_source(),
            config: self.config.into(),
            boundary: self.boundary,
            view_config: self.view_config,
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct ActorSpec {
    display: Display,
    ports: PortRule,
    runtime_inlets: &'static [RuntimeInlet],
    requires: Box<[RequireRule]>,
    effect: EffectDeclaration,
    is_source: bool,
    config: ConfigSchema,
    boundary: Option<BoundaryPortRule>,
    view_config: Option<Value>,
}

impl ActorSpec {
    #[must_use]
    pub const fn view_config(&self) -> Option<&Value> {
        self.view_config.as_ref()
    }

    #[must_use]
    pub const fn display(&self) -> &Display {
        &self.display
    }

    #[must_use]
    pub const fn ports(&self) -> &PortRule {
        &self.ports
    }

    /// Private execution ports; never part of `ports()` or `expand_ports()`.
    pub const fn runtime_inlets(&self) -> &'static [RuntimeInlet] {
        self.runtime_inlets
    }

    #[must_use]
    pub const fn requires(&self) -> &[RequireRule] {
        &self.requires
    }

    #[must_use]
    pub const fn effect(&self) -> &EffectDeclaration {
        &self.effect
    }

    #[must_use]
    pub const fn is_source(&self) -> bool {
        self.is_source
    }

    #[must_use]
    pub const fn config(&self) -> &ConfigSchema {
        &self.config
    }

    /// Exact pipeline-boundary semantics, when this registration declares one.
    #[must_use]
    pub const fn boundary(&self) -> Option<&BoundaryPortRule> {
        self.boundary.as_ref()
    }

    /// Returns whether the boundary accepts writes and exposes an outlet inside its scope.
    #[must_use]
    pub fn is_writable_boundary(&self) -> bool {
        self.boundary().is_some_and(|boundary| {
            boundary.direction() == BoundaryPortDirection::Inlet && boundary.side() == Side::Outlet
        })
    }

    /// Structural config is owned by the registration's port and capability rules.
    pub fn config_is_structural(&self, slot: &circular_core::FieldPath) -> bool {
        use crate::capabilities::Condition;
        use crate::ports::TypeRule;
        let overlaps = |path: &crate::capabilities::ConfigPath| {
            path.segments()
                .iter()
                .zip(slot.segments())
                .all(|(segment, key)| segment.as_key() == Some(key.as_str()))
        };
        let reads_type = |rule: &TypeRule| match rule {
            TypeRule::FromConfigType(path) | TypeRule::FromSnippet { at: path, .. } => {
                overlaps(path)
            }
            TypeRule::Fixed(_) | TypeRule::Var(_) => false,
        };
        fn reads_ports(
            ports: &crate::ports::PortRule,
            overlaps: &impl Fn(&crate::capabilities::ConfigPath) -> bool,
            reads_type: &impl Fn(&TypeRule) -> bool,
        ) -> bool {
            ports
                .dynamic()
                .iter()
                .any(|rule| overlaps(rule.source()) || reads_type(rule.template().ty()))
                || ports
                    .choices()
                    .iter()
                    .any(|choice| overlaps(choice.source()))
                || ports.branches().iter().any(|branch| {
                    overlaps(branch.at()) || reads_ports(branch.rule(), overlaps, reads_type)
                })
        }
        (self
            .requires
            .iter()
            .any(|rule| crate::capability_config::name(rule.capability()).is_some())
            && overlaps(&crate::ConfigPath::root().join_key(crate::capability_config::FIELD)))
            || reads_ports(&self.ports, &overlaps, &reads_type)
            || self
                .boundary
                .as_ref()
                .is_some_and(|boundary| reads_type(boundary.ty()))
            || self.requires.iter().any(|rule| match rule.condition() {
                Condition::Always => false,
                Condition::ConfigPresent(path)
                | Condition::ConfigAbsent(path)
                | Condition::ConfigEquals { at: path, .. } => overlaps(path),
            })
    }

    pub fn expand_ports(
        &self,
        config: &circular_runtime::FoldedConfig,
    ) -> Result<crate::ports::PortSet, crate::ports::PortExpansionError> {
        self.ports.expand(config.value(), &self.config)
    }

    /// Expand ports with the exact protocol-derived identity required by a
    /// pipeline-boundary registration. Ordinary registrations reject a
    /// supplied id only by ignoring it; the id has no semantic role there.
    pub fn expand_ports_at(
        &self,
        config: &circular_runtime::FoldedConfig,
        boundary_id: Option<crate::ports::PortId>,
    ) -> Result<crate::ports::PortSet, crate::ports::PortExpansionError> {
        match &self.boundary {
            Some(boundary) => boundary.expand(
                boundary_id.ok_or(crate::ports::PortExpansionError::BoundaryIdentityRequired)?,
                config.value(),
                &self.config,
            ),
            None => self.expand_ports(config),
        }
    }

    #[must_use]
    pub fn boundary_undeclared_any(&self, config: &circular_runtime::FoldedConfig) -> bool {
        self.boundary
            .as_ref()
            .is_some_and(|boundary| boundary.undeclared_any(config.value(), &self.config))
    }
}

#[cfg(test)]
mod capability_reference_tests {
    use circular_core::{ActorType, FieldPath};

    #[test]
    fn policy_slots_and_their_descendants_are_structural() {
        let policies = FieldPath::root().key(crate::capability_config::FIELD);
        for actor in [
            ActorType::Request,
            ActorType::Notify,
            ActorType::File,
            ActorType::ToolExecutor,
            ActorType::Agent,
        ] {
            let spec = crate::registration(actor).spec();
            assert!(spec.config_is_structural(&policies), "{actor:?}");
            assert!(
                spec.config_is_structural(&policies.key("HttpFetch").key("hosts")),
                "{actor:?}"
            );
        }
        assert!(
            !crate::registration(ActorType::Request)
                .spec()
                .config_is_structural(&FieldPath::root().key("url"))
        );
    }
}
