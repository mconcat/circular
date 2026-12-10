//! Webhook source registration.
use super::*;

pub(crate) fn webhook_source() -> SpecSource<ExternalEffect> {
    let body_envelope = Shape::Object {
        fields: FieldMap::try_new(vec![(
            Name::from_static("body"),
            Shape::Base(BaseShape::String),
        )])
        .expect("webhook event has one body field"),
        open: false,
    };
    let fixed = PortSet::try_new(
        Vec::new(),
        vec![primary_outlet(
            "event",
            Flow::Stream(body_envelope),
            "Event",
        )],
    )
    .expect("webhook has one primary event outlet");
    published_external_source(
        actor_label("Webhook"),
        Description::from_static("Receive HTTP POST requests on a local loopback port."),
        PortRule::new(fixed, Box::new([])),
        RequireRules::external(
            RequireRule::new(Capability::NetworkListen, Condition::Always),
            [],
        ),
        ExternalEffect::new(Durability::Direct, failed_stand_ins(EffectCtor::Listen, [])),
        create_config_schema([
            described(
                (
                    config_path("listen"),
                    mandatory_slot(Shape::Base(BaseShape::String), None),
                ),
                "Listen address",
                "Numeric loopback address and port, such as 127.0.0.1:32180.",
            ),
            described(
                (
                    config_path("path"),
                    optional_slot(Shape::Base(BaseShape::String), Value::string("/"), None)
                        .preserving_omission(),
                ),
                "Path",
                "Request path to accept. Defaults to / when omitted.",
            ),
            described(
                (
                    config_path("bearer_secret"),
                    ConfigSlot::try_new(
                        ConfigSpace::unconstrained(Shape::Base(BaseShape::String)),
                        Required::Omittable { absent: None },
                        None,
                    )
                    .expect("omittable bearer secret"),
                ),
                "Bearer secret",
                "Secret file name in the state secrets directory for Authorization: Bearer checks.",
            ),
        ]),
    )
    .with_view_config(view_defaults([
        ("heading", Value::string("Webhook events")),
        ("side", Value::string("emitted")),
    ]))
}
