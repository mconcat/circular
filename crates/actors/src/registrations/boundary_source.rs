//! Boundary-source registration sources.

use super::support::*;
use crate::config::SlotKind;

pub(crate) fn text_source() -> SpecSource<NoExternalEffect> {
    let bang = InletSpec::try_new(
        authored_port_id("bang"),
        Flow::Stream(Shape::Any),
        Arity::Many,
        Presence::Optional,
        true,
        port_label("Bang"),
    )
    .expect("optional text bang has no default to mismatch")
    .with_direct_injection();
    let set = InletSpec::try_new(
        authored_port_id("set"),
        Flow::Stream(Shape::Var(Name::from_static("Content"))),
        Arity::Many,
        Presence::Optional,
        false,
        port_label("Set"),
    )
    .expect("optional text set has no default to mismatch");
    let fixed = PortSet::try_new(
        vec![bang, set],
        vec![primary_outlet(
            "text",
            Flow::Stream(Shape::Var(Name::from_static("Content"))),
            "Content",
        )],
    )
    .expect("text ports are distinct in each direction");
    let arms: Vec<_> = crate::text_actor::text_format_arms()
        .into_iter()
        .map(|(tag, shape)| (tag, Flow::Stream(shape)))
        .collect();
    let set_choice = FlowChoice::new(
        Side::Inlet,
        authored_port_id("set"),
        crate::text_actor::FORMAT_SLOT.path(),
        arms.clone(),
    );
    let out_choice = FlowChoice::new(
        Side::Outlet,
        authored_port_id("text"),
        crate::text_actor::FORMAT_SLOT.path(),
        arms,
    );
    published_effect_free_source(
        actor_label("Text"),
        Description::from_static("Hold text or JSON and send it on startup or when triggered."),
        PortRule::new(fixed, Box::new([])).with_flow_choices(Box::new([set_choice, out_choice])),
        create_config_schema([
            described(
                (
                    config_path(crate::text_actor::TEXT_FORMAT_FIELD),
                    optional_slot_in(
                        crate::text_actor::FORMAT_SLOT.space(),
                        Value::string(crate::text_actor::TextFormat::Text.as_str()),
                        None,
                    )
                    .preserving_omission(),
                ),
                "Format",
                "Selects plain text or structured JSON content.",
            ),
            starting(
                described(
                    (
                        config_path("text"),
                        mandatory_slot(Shape::Base(BaseShape::String), None),
                    ),
                    "Content",
                    "Text or JSON literal to send when triggered.",
                ),
                Value::string(""),
            ),
            described(
                (
                    config_path(crate::text_actor::EMIT_ON_START_FIELD),
                    optional_slot(Shape::Base(BaseShape::Bool), Value::Bool(false), None)
                        .preserving_omission(),
                ),
                "Send on startup",
                "Whether to emit the stored content once when the actor starts.",
            ),
        ]),
    )
    .with_view_config(view_defaults([
        ("heading", Value::string("Content")),
        ("side", Value::string("emitted")),
        ("spark", Value::string("none")),
    ]))
}

pub(crate) fn timer_source() -> SpecSource<NoExternalEffect> {
    let bang = InletSpec::try_new(
        authored_port_id("bang"),
        Flow::Stream(Shape::Any),
        Arity::Many,
        Presence::Optional,
        true,
        port_label("Bang"),
    )
    .expect("optional timer inlet has no default to mismatch")
    .with_direct_injection();
    let fixed = PortSet::try_new(
        vec![bang],
        vec![primary_outlet(
            "tick",
            Flow::Stream(Shape::Object {
                fields: FieldMap::try_new(vec![(
                    Name::from_static("sequence"),
                    Shape::Base(BaseShape::UInt),
                )])
                .expect("timer tick is one sequence field"),
                open: false,
            }),
            "Tick",
        )],
    )
    .expect("timer has one inlet and one outlet");

    published_effect_free_source(
        actor_label("Timer"),
        Description::from_static("Send a numbered tick at a fixed interval."),
        PortRule::new(fixed, Box::new([])),
        suppressed_create_config_schema(
            [starting(
                timed(
                    mandatory_typed(&crate::timer_actor::EVERY),
                    "Interval",
                    "The interval between ticks.",
                ),
                Value::Int(1000),
            )],
            decision_suppression(crate::STALE_TIMER_FIRE),
        ),
    )
    .with_view_config(view_defaults([
        ("heading", Value::string("Periodic ticks")),
        ("count_label", Value::string("ticks emitted")),
    ]))
}

pub(crate) fn form_source() -> SpecSource<NoExternalEffect> {
    use circular_protocol::port_type::{PortFlow, PortShape, encode_port_flow};
    let fields = config_path("fields");
    let empty_record = encode_port_flow(&PortFlow::Stream(PortShape::Object {
        fields: Vec::new(),
        open: false,
    }))
    .expect("a closed record with no fields encodes");
    published_effect_free_source(
        actor_label("Form"),
        Description::from_static("A form you fill in and submit; its fields arrive as one event."),
        PortRule::new(PortSet::empty(), Box::new([])),
        create_config_schema([(
            fields.clone(),
            ConfigSlot::try_new(
                ConfigSpace::try_new(
                    Shape::Array(Box::new(Shape::Any)),
                    ConfigConstraint::CanonicalTypeExpr,
                )
                .expect("form fields preserve the canonical type-expression domain"),
                Required::Mandatory,
                None,
            )
            .expect("mandatory form fields have no default to mismatch")
            .starting_at(empty_record)
            .expect("a closed record stream is a canonical type expression")
            .with_text(
                "Fields",
                "The type of the submitted value. Open records accept extra fields.",
            ),
        )]),
    )
    .with_boundary(BoundaryPortRule::new(
        circular_protocol::boundary_port::BoundaryPortDirection::Inlet,
        Side::Outlet,
        TypeRule::FromConfigType(fields),
        port_label("Commit"),
    ))
    .with_view_config(view_defaults([("heading", Value::string("Input form"))]))
}
