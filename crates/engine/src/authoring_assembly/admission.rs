
use circular_actors::CreateInputAdmissionError;
use circular_core::Value;
use circular_protocol::declaration_payload::{
    self, Anchor, EditCommand, QueryPage, Rejected, ScopeSegment, Terminal,
};
use circular_protocol::rejection_code::{Reasoned, RejectionReason};
use circular_protocol::{DeclarationVerb, Partition};

use super::projection::BuildError;
use super::rejection::{BuildStep, FoldRejection, TemplateFault};
use super::tables::Delta;
use super::verb::{ContentVerb, accepted_item};
use super::{fold as assembly, ledger as authoring};
use crate::execution_profile::AuthoringBindings;

pub(crate) const AUTHORING_EDIT_ADMISSION_QUERY: &str = "authoring.edit-admission";

pub(crate) fn edit_admission_page(
    args: Value,
    authority: &authoring::AuthoringState,
    bindings: &AuthoringBindings,
) -> Result<QueryPage, Rejected> {
    let argument = |message: String, field: &str| Rejected {
        at: Some(Value::string(field)),
        ..RejectionReason::Malformed.reject(Partition::Query, message)
    };
    let Value::Object(object) = args else {
        return Err(RejectionReason::Malformed.reject(
            Partition::Query,
            format!("Pass an object to the {AUTHORING_EDIT_ADMISSION_QUERY} query"),
        ));
    };
    let mut fields = object.into_map();
    let scope = fields.remove("scope").ok_or_else(|| {
        argument(
            format!("{AUTHORING_EDIT_ADMISSION_QUERY} has no scope"),
            "scope",
        )
    })?;
    let commands = fields.remove("commands").ok_or_else(|| {
        argument(
            format!("{AUTHORING_EDIT_ADMISSION_QUERY} has no commands"),
            "commands",
        )
    })?;
    if let Some((unknown, _)) = fields.into_iter().next() {
        return Err(argument(
            format!("unknown field {unknown:?} in {AUTHORING_EDIT_ADMISSION_QUERY}"),
            &unknown,
        ));
    }
    let scope = declaration_payload::decode_scope_identity(scope).map_err(|error| {
        argument(
            format!("{AUTHORING_EDIT_ADMISSION_QUERY} scope: {error}"),
            "scope",
        )
    })?;
    let Value::Array(commands) = commands else {
        return Err(argument(
            format!("{AUTHORING_EDIT_ADMISSION_QUERY} requires an Array for commands"),
            "commands",
        ));
    };
    let (candidate, delta) = edit_candidate(authority, scope.clone(), commands, Partition::Query)?;
    let refusal = |error| edit_rejection(None, assembly_rejection(error, Partition::Query));
    let (promotion, staged) = authority.validate(candidate, &delta).map_err(refusal)?;
    admit_live_plan(authority, &promotion.plan, &promotion.ports, bindings).map_err(refusal)?;
    let facts = staged.actor_ports(&scope).map_err(refusal)?;
    let malformed = |message: String| RejectionReason::Malformed.reject(Partition::Query, message);
    let mut items = crate::actor_catalog::authoring_port_items(facts).map_err(malformed)?;
    if scope.is_empty() {
        let templates = crate::actor_catalog::authoring_template_port_items(&staged);
        items.extend(templates.map_err(malformed)?);
    }
    Ok(QueryPage {
        cut: None,
        folded_from: None,
        reached: None,
        anchor: Value::Null,
        items,
        terminal: Terminal::Complete,
    })
}

pub(crate) fn apply_content(
    verb: DeclarationVerb,
    payload: &[u8],
    candidate: &mut assembly::EditCandidate,
    partition: Partition,
) -> Result<(Value, Delta), Rejected> {
    let malformed = || {
        let reason = RejectionReason::MalformedPayload;
        reason.reject(partition, reason.message())
    };
    let item = accepted_item(verb, payload).map_err(|_| malformed())?;
    let content = ContentVerb::from_accepted(&item).map_err(|_| malformed())?;
    validate_presentation_scope(&content)
        .map_err(|error| error.rejected(Partition::Declaration))?;
    let delta = candidate
        .apply(&content)
        .map_err(|rejection| rejection.rejected(Partition::Declaration))?;
    Ok((item, delta))
}

fn validate_presentation_scope(content: &ContentVerb) -> Result<(), FoldRejection> {
    match content {
        ContentVerb::SetPresentation {
            owner,
            presentation,
        } => {
            if let Some(Some(Anchor::Relative { target, .. } | Anchor::Align { target, .. })) =
                &presentation.anchor
                && target.scope != owner.scope()
            {
                return Err(FoldRejection::Build {
                    step: BuildStep::Finish,
                    error: BuildError::PresentationAnchorOutsideScope {
                        owner: owner.clone(),
                        target: target.clone(),
                    },
                });
            }
        }
        ContentVerb::UpsertTemplate { commands, .. } => {
            for command in commands {
                let verb =
                    ContentVerb::from_snapshot_item(command).map_err(TemplateFault::Command)?;
                validate_presentation_scope(&verb)?;
            }
        }
        _ => {}
    }
    Ok(())
}

pub(crate) fn edit_candidate(
    authority: &authoring::AuthoringState,
    scope: Vec<ScopeSegment>,
    commands: Vec<Value>,
    partition: Partition,
) -> Result<(assembly::EditCandidate, Delta), Rejected> {
    let mut candidate = authority
        .target_candidate(scope)
        .map_err(|error| edit_rejection(None, error.rejected(partition)))?;
    let mut delta = Delta::default();
    for (index, command) in commands.into_iter().enumerate() {
        let at_command = |rejected: Rejected| edit_rejection(Some(index), rejected);
        let EditCommand { verb, body } = declaration_payload::decode_edit_command(command)
            .map_err(|error| {
                at_command(RejectionReason::Malformed.reject(
                    partition,
                    format!(
                        "an edit command is not a [content verb tag, body bytes] pair: {error}"
                    ),
                ))
            })?;
        let (item, applied) =
            apply_content(verb, &body, &mut candidate, partition).map_err(at_command)?;
        candidate.accepted_commands.push(item);
        delta = delta.then(applied);
    }
    Ok((candidate, delta))
}

pub(crate) fn assembly_rejection(error: FoldRejection, partition: Partition) -> Rejected {
    let rejected = error.rejected(partition);
    let at = match (error.config_admission(), error.config_slot()) {
        (Some(admission), _) => config_admission_at(admission),
        (None, Some(slot)) => config_slot_at(slot),
        (None, None) => rejected.at,
    };
    Rejected { at, ..rejected }
}

pub(crate) fn admit_live_plan(
    authority: &authoring::AuthoringState,
    plan: &crate::authoring_assembly::projection::AuthoredProjection,
    ports: &crate::ResolvedRevisionPorts,
    bindings: &AuthoringBindings,
) -> Result<(), FoldRejection> {
    bindings.admit_standing_actors(plan, &ports.inlets(), None, || authority.current_plan())
}

pub(crate) fn edit_rejection(command: Option<usize>, rejected: Rejected) -> Rejected {
    let entries = command
        .map(|index| {
            (
                "command",
                Value::Int(i64::try_from(index).expect("a command index fits the Int carrier")),
            )
        })
        .into_iter()
        .chain(rejected.at.clone().map(|at| ("at", at)))
        .collect::<Vec<_>>();
    let at = (!entries.is_empty()).then(|| Value::object(entries).expect("two distinct keys"));
    Rejected { at, ..rejected }
}

pub(crate) fn config_admission_at(error: &CreateInputAdmissionError) -> Option<Value> {
    match error {
        CreateInputAdmissionError::UnknownField { key, .. } => Some(Value::String(key.clone())),
        CreateInputAdmissionError::EmptySchemaRequiresNull
        | CreateInputAdmissionError::RootNotObject => None,
        error => config_slot_at(&error.path()),
    }
}

pub(crate) fn config_slot_at(path: &circular_actors::ConfigPath) -> Option<Value> {
    config_path_value(path).ok()
}

pub(crate) fn config_path_value(path: &circular_actors::ConfigPath) -> Result<Value, String> {
    let segments = path
        .segments()
        .iter()
        .map(|segment| {
            if let Some(key) = segment.as_key() {
                Ok(Value::array([Value::Int(1), Value::String(key.to_owned())]))
            } else if let Some(index) = segment.as_index() {
                let index = i64::try_from(index)
                    .map_err(|_| "config path index is too large for Value::Int".to_owned())?;
                Ok(Value::array([Value::Int(2), Value::Int(index)]))
            } else {
                unreachable!("config path segment sum is closed")
            }
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(Value::Array(segments))
}
