//! Tool-only projection of registered conditional ports for SDK generation.
use actors::PortRule;
use circular_core::ActorType;
use circular_expr::Segment;
use serde_json::{Value, json};

fn rule(ports: &PortRule) -> Value {
    let outputs: Vec<_> = ports
        .fixed()
        .outlets()
        .iter()
        .map(|port| json!({"id": port.id().as_str(), "primary": port.primary()}))
        .collect();
    json!({
        "in_ports": ports.fixed().inlets().iter().map(|port| {
            let mut value = json!({"id": port.id().as_str(), "primary": port.primary()});
            if port.injectable() { value["injectable"] = json!(true); }
            value
        }).collect::<Vec<_>>(),
        "out_ports": outputs,
        "branches": ports.branches().iter().map(|branch| {
            let mut item = json!({
                "at": branch.at().segments().iter().map(|segment| match segment {
                    Segment::Key(key) => json!(key), Segment::Index(index) => json!(index),
                }).collect::<Vec<_>>(),
                "rule": rule(branch.rule()),
            });
            if let Some(value) = branch.value() {
                item["value"] = json!(value);
            }
            item
        }).collect::<Vec<_>>(),
    })
}
fn main() -> std::io::Result<()> {
    let rows: serde_json::Map<_, _> = ActorType::ALL
        .into_iter()
        .filter_map(|actor| {
            let ports = actors::registration(actor).spec().ports();
            (!ports.branches().is_empty()).then(|| (actor.as_str().to_owned(), rule(ports)))
        })
        .collect();
    let output = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../sdk/typescript/packages/specs/generated/config-ports.json");
    std::fs::write(
        output,
        format!("{}\n", serde_json::to_string_pretty(&rows)?),
    )
}
