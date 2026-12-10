//! Terminal bindings live in the daemon settings document, outside the journal.
use crate::agent_harness_payload::{fields, nullable, read_settings, settings_value, text_or_null};
use crate::wire_value::{
    PayloadRejection, exhausted, object, object_fields, optional, take, text_of,
};
use circular_core::{Ceilings, Value, encode};
use std::collections::BTreeMap;

pub const AGENT_TERMINALS_QUERY: &str = "agent.terminals";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SetAgentTerminal {
    pub name: String,
    pub program: Option<String>,
    pub declaration: Option<String>,
    pub settings: BTreeMap<String, String>,
}

pub fn encode_set_agent_terminal(
    request: &SetAgentTerminal,
    ceilings: Ceilings,
) -> Result<Vec<u8>, PayloadRejection> {
    let mut entries = vec![
        ("name", Value::string(&request.name)),
        ("program", nullable(request.program.as_deref())),
    ];
    if request.program.is_none() {
        if request.declaration.is_some() {
            return Err(PayloadRejection::WrongCarrier { key: "declaration" });
        }
        if !request.settings.is_empty() {
            return Err(PayloadRejection::WrongCarrier { key: "settings" });
        }
    }
    if let Some(declaration) = &request.declaration {
        entries.push(("declaration", Value::string(declaration)));
    }
    if !request.settings.is_empty() {
        entries.push(("settings", settings_value(&request.settings)));
    }
    encode(
        &Value::object(entries).expect("distinct request keys"),
        ceilings,
    )
    .map_err(PayloadRejection::Codec)
}

pub fn decode_set_agent_terminal(
    bytes: &[u8],
    ceilings: Ceilings,
) -> Result<SetAgentTerminal, PayloadRejection> {
    let mut fields = object(bytes, ceilings)?;
    let name = text_of(take(&mut fields, "name")?, "name")?;
    let program = text_or_null(take(&mut fields, "program")?, "program")?;
    let declaration = optional(&mut fields, "declaration");
    let settings = optional(&mut fields, "settings");
    if program.is_none() {
        if declaration.is_some() {
            return Err(PayloadRejection::WrongCarrier { key: "declaration" });
        }
        if settings.is_some() {
            return Err(PayloadRejection::WrongCarrier { key: "settings" });
        }
    }
    let declaration = declaration
        .map(|value| text_of(value, "declaration"))
        .transpose()?;
    let settings = settings.map(read_settings).transpose()?.unwrap_or_default();
    exhausted(fields)?;
    Ok(SetAgentTerminal {
        name,
        program,
        declaration,
        settings,
    })
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentTerminalRow {
    /// The binding name.
    pub name: String,
    /// The executable stored in the settings document.
    pub program: String,
    /// Operator-authored settings; declaration defaults are not copied here.
    pub settings: BTreeMap<String, String>,
    /// Judged destinations after settings substitution, in declaration order and EgressEntry's canonical spelling.
    pub egress: Vec<String>,
}

pub fn agent_terminal_row_value(row: &AgentTerminalRow) -> Value {
    fields([
        ("name", Value::string(&row.name)),
        ("program", Value::string(&row.program)),
        ("settings", settings_value(&row.settings)),
        ("egress", Value::array(row.egress.iter().map(Value::string))),
    ])
}

pub fn decode_agent_terminal_row(value: Value) -> Result<AgentTerminalRow, PayloadRejection> {
    let mut row = object_fields(value, "agent.terminals row")?;
    let name = text_of(take(&mut row, "name")?, "name")?;
    let program = text_of(take(&mut row, "program")?, "program")?;
    let settings = read_settings(take(&mut row, "settings")?)?;
    let Value::Array(egress) = take(&mut row, "egress")? else {
        return Err(PayloadRejection::WrongCarrier { key: "egress" });
    };
    let egress = egress
        .into_iter()
        .map(|value| text_of(value, "egress"))
        .collect::<Result<_, _>>()?;
    exhausted(row)?;
    Ok(AgentTerminalRow {
        name,
        program,
        settings,
        egress,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LedgerTransitionVerb, StableVerb, encode_header};
    use circular_core::Boundary;

    #[test]
    fn agent_terminal_payload_bytes() {
        const WIRE: Ceilings = Ceilings::for_boundary(Boundary::Wire);
        assert_eq!(
            encode_header(
                1,
                StableVerb::LedgerTransition(LedgerTransitionVerb::SetAgentTerminal),
                7,
                0
            ),
            [0, 1, 6, 91, 0, 0, 0, 7, 0, 0, 0, 0]
        );
        let bind = b"\x08\x00\x00\x00\x04\x00\x00\x00\x0bdeclaration\x05\x00\x00\x00\x08name='t'\x00\x00\x00\x04name\x05\x00\x00\x00\x01t\x00\x00\x00\x07program\x05\x00\x00\x00\x07/bin/sh\x00\x00\x00\x08settings\x08\x00\x00\x00\x01\x00\x00\x00\x04port\x05\x00\x00\x00\x046767";
        let erase = b"\x08\x00\x00\x00\x02\x00\x00\x00\x04name\x05\x00\x00\x00\x01t\x00\x00\x00\x07program\x01";
        let request = SetAgentTerminal {
            name: "t".into(),
            program: Some("/bin/sh".into()),
            declaration: Some("name='t'".into()),
            settings: BTreeMap::from([("port".into(), "6767".into())]),
        };
        let unbind = SetAgentTerminal {
            name: "t".into(),
            program: None,
            declaration: None,
            settings: BTreeMap::new(),
        };
        for (literal, request) in [(&bind[..], request), (&erase[..], unbind)] {
            assert_eq!(encode_set_agent_terminal(&request, WIRE).unwrap(), literal);
            assert_eq!(decode_set_agent_terminal(literal, WIRE).unwrap(), request);
        }
    }
}
