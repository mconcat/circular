
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ConfigChangeOutcome {
    Absorbed,
    #[default]
    ReplaceIncarnation,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActorState<V> {
    schema: V,
    bytes: Box<[u8]>,
}

impl<V> ActorState<V> {
    #[must_use]
    pub fn new(schema: V, bytes: impl Into<Box<[u8]>>) -> Self {
        Self {
            schema,
            bytes: bytes.into(),
        }
    }

    #[must_use]
    pub const fn schema(&self) -> &V {
        &self.schema
    }

    #[must_use]
    pub const fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    #[must_use]
    pub fn into_parts(self) -> (V, Box<[u8]>) {
        (self.schema, self.bytes)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Checkpoint<V, I> {
    state: Option<ActorState<V>>,
    pending: BTreeSet<I>,
}

impl<V, I: Ord> Checkpoint<V, I> {
    #[must_use]
    pub fn new(state: Option<ActorState<V>>, pending: impl IntoIterator<Item = I>) -> Self {
        Self {
            state,
            pending: pending.into_iter().collect(),
        }
    }

    #[must_use]
    pub const fn state(&self) -> Option<&ActorState<V>> {
        self.state.as_ref()
    }

    #[must_use]
    pub const fn pending(&self) -> &BTreeSet<I> {
        &self.pending
    }

    #[must_use]
    pub fn into_parts(self) -> (Option<ActorState<V>>, BTreeSet<I>) {
        (self.state, self.pending)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
#[repr(isize)]
pub enum ActorRestoreError<V> {
    SchemaBeyondLadder { schema: V } = 0,
    DecodeFailed { schema: V } = 1,
    StateInvariantViolated { schema: V } = 3,
}

impl<V> ActorRestoreError<V> {
    #[must_use]
    pub const fn schema(&self) -> &V {
        match self {
            Self::SchemaBeyondLadder { schema }
            | Self::DecodeFailed { schema }
            | Self::StateInvariantViolated { schema } => schema,
        }
    }
}

/// Internal checkpoint encoding failures retain their typed cause; no wire representation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ActorCheckpointError {
    Value(circular_core::CodecError),
    PayloadShape(circular_protocol::port_type::PortTypeCodecError),
}

impl From<circular_core::CodecError> for ActorCheckpointError {
    fn from(error: circular_core::CodecError) -> Self {
        Self::Value(error)
    }
}

impl From<circular_protocol::port_type::PortTypeCodecError> for ActorCheckpointError {
    fn from(error: circular_protocol::port_type::PortTypeCodecError) -> Self {
        Self::PayloadShape(error)
    }
}

impl std::fmt::Display for ActorCheckpointError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Value(error) => write!(formatter, "checkpoint value: {error}"),
            Self::PayloadShape(error) => write!(formatter, "checkpoint payload shape: {error}"),
        }
    }
}

impl std::error::Error for ActorCheckpointError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Value(error) => Some(error),
            Self::PayloadShape(error) => Some(error),
        }
    }
}

pub trait EditableActor {
    type StateVersion: Clone;
    type EffectId: Clone + Ord;

    fn on_config_change(&mut self, _config: &crate::FoldedConfig) -> ConfigChangeOutcome {
        ConfigChangeOutcome::ReplaceIncarnation
    }

    /// The container folds the actual, recorded disposition before another input.
    fn on_instance_disposition(
        &mut self,
        _intent: &crate::InstanceIntent,
        _disposition: crate::InstanceDisposition,
    ) -> Option<crate::ScheduleSpec> {
        None
    }

    /// Fold the recorded interrupt before admitting another input to this incarnation.
    fn on_force_pause(&mut self) {}

    /// Owned cells that must retire when this container's key meaning changes.
    fn instance_retirements(&self) -> Vec<crate::InstanceIntent> {
        Vec::new()
    }

    /// Whether this incarnation has released its owned resources after Closing.
    /// An error is a terminal close failure, recorded by the actor's outcome
    /// turn. Replacement may proceed; retirement must not claim successful release.
    fn close_status(&self) -> Result<bool, crate::EffectFailure> {
        Ok(true)
    }

    fn waiting(
        &self,
    ) -> Option<(
        circular_protocol::actor_events::ActorHealthReason,
        circular_core::RecordedInstant,
    )> {
        None
    }

    /// Questions this actor sent and has not yet folded an answer for: the question bytes,
    /// when it was asked, and the name this actor's own input gives the answer (an agent's
    /// captured program path).
    fn unanswered(&self) -> Vec<(Box<[u8]>, circular_core::RecordedInstant, String)> {
        Vec::new()
    }

    /// Move the share that belongs to the actor rather than to this incarnation (an agent's
    /// unanswered questions and the inputs they owe) into `to`, the incarnation that follows.
    /// The kernel calls it at replacement and after a retiring incarnation's turn, between two
    /// incarnations of the same actor in one task, and never opens the share. It moves, so this
    /// incarnation holds none of it afterwards. True when something moved. A `to` of another
    /// kind receives nothing. The default moves nothing.
    fn hand_over(&mut self, _to: &mut Self) -> bool
    where
        Self: Sized,
    {
        false
    }

    /// Encode owned state for snapshots. Encoding failure is
    /// an error; `Ok(None)` means no available checkpoint (or no state, if stateless).
    fn try_checkpoint(
        &self,
    ) -> Result<Option<ActorState<Self::StateVersion>>, ActorCheckpointError> {
        Ok(None)
    }

    fn stateless(&self) -> bool {
        false
    }

    fn restore(
        &mut self,
        _state: ActorState<Self::StateVersion>,
    ) -> Result<(), ActorRestoreError<Self::StateVersion>> {
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CheckpointRestore<V, I> {
    NotAvailable,
    Restored { pending: BTreeSet<I> },
    Rejected { error: ActorRestoreError<V> },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_change_requires_restart() {
        assert_eq!(
            ConfigChangeOutcome::default(),
            ConfigChangeOutcome::ReplaceIncarnation
        );
    }
}
