//! Transform-family registration sources.

use super::support::*;

pub(crate) fn tap_source() -> SpecSource<NoExternalEffect> {
    published_effect_free_source(
        actor_label("Tap"),
        Description::from_static("Pass events through unchanged, so you can watch them."),
        event_passthrough_rule(Shape::Var(Name::from_static("T"))),
        SealedConfigSchema::empty(),
    )
    .with_view_config(view_defaults([
        ("heading", Value::string("Record stream")),
        ("side", Value::string("arrivals")),
    ]))
}
