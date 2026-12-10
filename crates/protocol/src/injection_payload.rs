
use circular_core::{Ceilings, Value};

use crate::declaration_payload::{PlanExportKey, decode_plan_export_key};
use crate::scope_identity::{PlanActorKey, decode_plan_actor_key};
use crate::wire_value::{PayloadRejection, bytes_of, exhausted, object, take, unsigned_of};
use crate::{ResizeTerminal, TypeKeys};

#[derive(Clone, Debug, PartialEq)]
pub struct Inject {
    pub mount: PlanExportKey,
    pub payload: Value,
    pub idempotency: Vec<u8>,
}

pub fn decode_inject(bytes: &[u8], ceilings: Ceilings) -> Result<Inject, PayloadRejection> {
    let mut fields = object(bytes, ceilings)?;
    let idempotency = bytes_of(take(&mut fields, "idempotency")?, "idempotency")?;
    if idempotency.is_empty() {
        return Err(PayloadRejection::WrongCarrier { key: "idempotency" });
    }
    let TypeKeys { mount, payload } = mount_payload(fields)?;
    Ok(Inject {
        mount,
        payload,
        idempotency,
    })
}

pub fn decode_type_keys(
    bytes: &[u8],
    ceilings: Ceilings,
) -> Result<TypeKeys<PlanExportKey, Value>, PayloadRejection> {
    mount_payload(object(bytes, ceilings)?)
}

pub fn decode_resize_terminal(
    bytes: &[u8],
    ceilings: Ceilings,
) -> Result<ResizeTerminal<PlanActorKey>, PayloadRejection> {
    let mut fields = object(bytes, ceilings)?;
    let actor = decode_plan_actor_key(take(&mut fields, "actor")?)?;
    let cols = unsigned_of(take(&mut fields, "cols")?, "cols")?;
    let rows = unsigned_of(take(&mut fields, "rows")?, "rows")?;
    exhausted(fields)?;
    Ok(ResizeTerminal { actor, cols, rows })
}

fn mount_payload(
    mut fields: Vec<(String, Value)>,
) -> Result<TypeKeys<PlanExportKey, Value>, PayloadRejection> {
    let mount = decode_plan_export_key(take(&mut fields, "mount")?)?;
    let payload = take(&mut fields, "payload")?;
    exhausted(fields)?;
    Ok(TypeKeys { mount, payload })
}

