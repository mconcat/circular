use crate::{ConfigPath, CreateInputAdmissionError};
use circular_core::{ActorType, Value};

pub const APPROVAL_FIELD: &str = "approval";
pub const APPROVAL_VALUES: [&str; 2] = ["none", "required"];
const AGENT_CONTROL: &str = "control";

/// The command gate belongs to agent; capability and tool approvals keep their two values.
pub fn controlled(value: Option<&Value>) -> bool {
    value.and_then(Value::as_str) == Some(AGENT_CONTROL)
}

pub fn agent_required(value: Option<&Value>) -> Result<bool, &'static str> {
    if controlled(value) {
        Ok(false)
    } else {
        required(value)
    }
}

pub fn agent_approval_space() -> crate::ConfigSpace {
    space(&[APPROVAL_VALUES[0], APPROVAL_VALUES[1], AGENT_CONTROL])
}

#[must_use]
pub fn approval_space() -> crate::ConfigSpace {
    space(&APPROVAL_VALUES)
}
fn space(values: &[&str]) -> crate::ConfigSpace {
    crate::ConfigSpace::try_new(
        crate::Shape::Base(crate::BaseShape::String),
        crate::ConfigConstraint::ClosedTags(
            crate::ClosedTags::try_from_members(values.iter().copied())
                .expect("the approval values are a non-empty closed tag set"),
        ),
    )
    .expect("approval constrains strings")
}

pub fn required(value: Option<&Value>) -> Result<bool, &'static str> {
    match value {
        None => Ok(false),
        Some(Value::String(value)) if value == APPROVAL_VALUES[0] => Ok(false),
        Some(Value::String(value)) if value == APPROVAL_VALUES[1] => Ok(true),
        _ => Err("approval must be none or required"),
    }
}

pub(crate) fn admit_beyond_schema(
    actor_type: ActorType,
    config: &Value,
    references: &[ConfigPath],
    part: crate::config::AdmissionPart,
) -> Result<(), CreateInputAdmissionError> {
    if actor_type != ActorType::ToolExecutor {
        return Ok(());
    }
    let tools_path = ConfigPath::root().join_key("tools");
    if !part.judges(crate::config::overlaps_reference(&tools_path, references)) {
        return Ok(());
    }
    if let Some(tools) = config
        .as_object()
        .and_then(|root| root.get("tools"))
        .and_then(Value::as_object)
    {
        for (name, tool) in tools.iter() {
            if let Some(tool) = tool.as_object() {
                required(tool.get(APPROVAL_FIELD)).map_err(|_| {
                    CreateInputAdmissionError::OutsideSpace {
                        path: tools_path.clone().join_key(name).join_key(APPROVAL_FIELD),
                        space: Some(approval_space()),
                    }
                })?;
            }
        }
    }
    Ok(())
}

