//! Boundary-sink registration sources.

use super::support::*;

pub static AGENT_SESSION_INLET: crate::spec::RuntimeInlet =
    crate::spec::RuntimeInlet::new("session", Flow::Stream(Shape::Any));

static FILE_LINE_INLET: std::sync::LazyLock<[crate::spec::RuntimeInlet; 1]> =
    std::sync::LazyLock::new(|| {
        [crate::spec::RuntimeInlet::new(
            "line",
            Flow::Stream(open_object_shape()),
        )]
    });

pub(crate) fn request_source() -> SpecSource<ExternalEffect> {
    let response = Shape::Object {
        fields: FieldMap::try_new(vec![
            (Name::from_static("status"), Shape::Base(BaseShape::UInt)),
            (Name::from_static("body"), Shape::Base(BaseShape::Bytes)),
            (Name::from_static("truncated"), Shape::Base(BaseShape::Bool)),
            (Name::from_static("retry_after_seconds"), Shape::Any),
        ])
        .expect("request response fields differ"),
        open: false,
    };
    let ports = PortSet::try_new(
        vec![required_primary_inlet(
            "event",
            Flow::Stream(Shape::Any),
            "Event",
        )],
        vec![primary_outlet(
            "response",
            Flow::Stream(response),
            "Response",
        )],
    )
    .expect("request input and output have different directions");
    let header = Shape::Object {
        fields: FieldMap::try_new(vec![(
            Name::from_static("name"),
            Shape::Base(BaseShape::String),
        )])
        .expect("request header name is one field"),
        open: true,
    };
    published_external_source(
        actor_label("Request"),
        Description::from_static("Send one HTTP request for each event."),
        PortRule::new(ports, Box::new([])),
        RequireRules::external(
            RequireRule::new(Capability::HttpFetch, Condition::Always),
            [],
        ),
        ExternalEffect::new(Durability::Direct, failed_stand_ins(EffectCtor::Http, [])),
        create_config_schema([
            capabilities_slot(PolicyDemand::EveryDeclared, "Permission for HTTP requests."),
            retry_slot("Time in milliseconds before each retry after a transient failure."),
            described(
                mandatory_typed(&crate::request_actor::METHOD),
                "Method",
                "The HTTP method.",
            ),
            described(
                (
                    config_path("url"),
                    mandatory_slot(Shape::Base(BaseShape::String), None),
                ),
                "URL",
                "",
            ),
            described(
                (
                    config_path("headers"),
                    optional_slot(
                        Shape::Array(Box::new(header)),
                        Value::Array(Vec::new()),
                        None,
                    ),
                ),
                "Headers",
                "",
            ),
        ]),
    )
    .with_view_config(view_defaults([
        ("heading", Value::string("Response")),
        (
            "fields",
            view_defaults([
                ("status", Value::array([Value::string("status")])),
                ("value", Value::array([Value::string("body")])),
            ]),
        ),
        ("side", Value::string("emitted")),
        ("spark", Value::string("none")),
    ]))
}

pub(crate) fn tool_executor_source() -> SpecSource<ExternalEffect> {
    published_external_source(
        actor_label("Tool executor"),
        Description::from_static("Run the file and program tools you allow."),
        PortRule::new(
            single_request_result_ports("call", "Call", "result", "Result"),
            Box::new([]),
        ),
        RequireRules::external(
            RequireRule::new(Capability::FsRead, Condition::Always),
            [
                RequireRule::new(Capability::FsWrite, Condition::Always),
                RequireRule::new(Capability::ProcessSpawn, Condition::Always),
            ],
        ),
        ExternalEffect::new(
            Durability::Direct,
            failed_stand_ins(
                EffectCtor::FileRead,
                [EffectCtor::FileWrite, EffectCtor::Spawn],
            ),
        ),
        create_config_schema([
            capabilities_slot(
                PolicyDemand::AuthoredTools,
                "One grant per effect the tools use.",
            ),
            described(
                (
                    config_path(crate::tool_executor_actor::EXCLUSIVE_FIELD),
                    optional_slot(Shape::Base(BaseShape::Bool), Value::Bool(false), None)
                        .preserving_omission(),
                ),
                "One call at a time",
                "Whether this actor waits for the results of its pending calls before it takes the next arrival.",
            ),
            described(
                (
                    config_path("tools"),
                    mandatory_slot(open_object_shape(), None),
                ),
                "Tools",
                "Each tool has a name and one effect. For example, read_log uses file_read with a path.",
            ),
        ]),
    )
    .with_view_config(view_defaults([("heading", Value::string("Tool activity"))]))
}

pub(crate) fn file_source() -> SpecSource<ExternalEffect> {
    use crate::config::SlotKind;
    let read = InletSpec::try_new(
        authored_port_id("read"),
        Flow::Stream(Shape::Any),
        Arity::Many,
        Presence::Optional,
        false,
        port_label("Read"),
    )
    .expect("optional bang has no default")
    .with_direct_injection();
    let rw_ports = PortSet::try_new(
        vec![
            required_primary_inlet("write", Flow::Stream(Shape::Any), "Write"),
            read,
        ],
        vec![primary_outlet(
            "content",
            Flow::Stream(Shape::Base(BaseShape::Bytes)),
            "Content",
        )],
    )
    .expect("file rw port names are unique");

    let control = InletSpec::try_new(
        authored_port_id("control"),
        Flow::Stream(Shape::Object {
            fields: FieldMap::try_new(vec![(
                Name::from_static("op"),
                Shape::Base(BaseShape::String),
            )])
            .expect("control pulse has one field"),
            open: false,
        }),
        Arity::Many,
        Presence::Optional,
        true,
        port_label("Control"),
    )
    .expect("optional tail control inlet has no default")
    .with_direct_injection();
    let tail_ports = PortSet::try_new(
        vec![control],
        vec![primary_outlet(
            "line",
            Flow::Stream(open_object_shape()),
            "Line",
        )],
    )
    .expect("file tail port names are unique");

    published_external_source(
        actor_label("File"),
        Description::from_static(
            "Read or replace one file (rw), or follow appended lines in matching files (tail).",
        ),
        PortRule::new(rw_ports, Box::new([])).with_config_value_branch(
            config_path(crate::file_actor::FILE_MODE_FIELD),
            crate::file_actor::FileMode::Tail.as_str(),
            PortRule::new(tail_ports, Box::new([])),
        ),
        RequireRules::external(
            RequireRule::new(Capability::FsRead, Condition::Always),
            [RequireRule::new(
                Capability::FsWrite,
                Condition::ConfigPresent(config_path("capabilities").join_key("FsWrite")),
            )],
        ),
        ExternalEffect::new(
            Durability::Direct,
            failed_stand_ins(EffectCtor::FileRead, [EffectCtor::FileWrite]),
        ),
        ConfigSchema::try_from_create_parts(
            [
                capabilities_slot(
                    PolicyDemand::EveryDeclared,
                    "Permissions to read or write the file.",
                ),
                described(
                    (
                        config_path(crate::file_actor::FILE_MODE_FIELD),
                        optional_slot_in(
                            crate::file_actor::MODE_SLOT.space(),
                            Value::string(crate::file_actor::FileMode::Rw.as_str()),
                            None,
                        )
                        .preserving_omission(),
                    ),
                    "Mode",
                    "Read/write handle (rw) or line-by-line tail subscription (tail).",
                ),
                described(
                    (
                        config_path("path"),
                        mandatory_slot(Shape::Base(BaseShape::String), None),
                    ),
                    "Path",
                    "Absolute file path (rw) or file pattern to follow (tail).",
                ),
                timed(
                    (
                        config_path(crate::file_actor::FILE_POLL_FIELD),
                        ConfigSlot::try_new(
                            interval_space(IntervalDomain::NonZeroMilliseconds),
                            Required::Omittable { absent: None },
                            None,
                        )
                        .expect("omittable tail poll interval"),
                    ),
                    "Poll interval",
                    "Milliseconds between tail reads. Defaults to 1000 when omitted.",
                ),
            ],
            [],
            [CreateInputRelation::RequiresValue {
                at: config_path(crate::file_actor::FILE_POLL_FIELD),
                other: config_path(crate::file_actor::FILE_MODE_FIELD),
                value: crate::file_actor::FileMode::Tail.as_str(),
            }],
            None,
        )
        .expect("file create inputs and tail poll relation are valid"),
    )
    .with_runtime_inlets(&*FILE_LINE_INLET)
    .with_view_config(view_defaults([("heading", Value::string("Content"))]))
}

pub(crate) fn notify_source() -> SpecSource<ExternalEffect> {
    published_external_source(
        actor_label("Notify"),
        Description::from_static("Send notifications at least the specified interval apart."),
        PortRule::new(
            single_sink_inlet("notification", "Notification"),
            Box::new([]),
        ),
        RequireRules::external(
            RequireRule::new(Capability::UserNotify, Condition::Always),
            [],
        ),
        ExternalEffect::new(
            Durability::Durable,
            failed_stand_ins(EffectCtor::Notify, []),
        ),
        ConfigSchema::try_from_create_parts(
            [
                capabilities_slot(
                    PolicyDemand::EveryDeclared,
                    "Permission to send notifications.",
                ),
                retry_slot("Delays in milliseconds between delivery retries."),
                described(
                    (
                        config_path("program"),
                        ConfigSlot::try_new(
                            ConfigSpace::unconstrained(Shape::Base(BaseShape::String)),
                            Required::Omittable { absent: None },
                            None,
                        )
                        .expect("omittable notify program"),
                    ),
                    "Program",
                    "Absolute path to a notification program called with title and body.",
                ),
                described(
                    (
                        config_path("webhook_url"),
                        ConfigSlot::try_new(
                            ConfigSpace::unconstrained(Shape::Base(BaseShape::String)),
                            Required::Omittable { absent: None },
                            None,
                        )
                        .expect("omittable notify webhook URL"),
                    ),
                    "Webhook URL",
                    "Incoming webhook URL using HTTPS, or HTTP on loopback.",
                ),
                described(
                    (
                        config_path("webhook_secret"),
                        ConfigSlot::try_new(
                            ConfigSpace::unconstrained(Shape::Base(BaseShape::String)),
                            Required::Omittable { absent: None },
                            None,
                        )
                        .expect("omittable notify webhook secret"),
                    ),
                    "Webhook secret",
                    "Secret file name in the state secrets directory holding the incoming webhook URL.",
                ),
                starting(
                    timed(
                        mandatory_typed(&crate::notify_actor::MINIMUM_INTERVAL),
                        "Minimum interval",
                        "The shortest gap between two submissions.",
                    ),
                    Value::Int(60_000),
                ),
                described(
                    mandatory_typed(&crate::notify_actor::DURING_INTERVAL),
                    "During the interval",
                    "What to do with a notification that arrives during the interval.",
                ),
            ],
            [],
            [
                CreateInputRelation::ForbiddenWhenPresent {
                    at: config_path("webhook_url"),
                    present: config_path("program"),
                },
                CreateInputRelation::ForbiddenWhenPresent {
                    at: config_path("webhook_secret"),
                    present: config_path("program"),
                },
                CreateInputRelation::ForbiddenWhenPresent {
                    at: config_path("program"),
                    present: config_path("webhook_url"),
                },
                CreateInputRelation::ForbiddenWhenPresent {
                    at: config_path("webhook_secret"),
                    present: config_path("webhook_url"),
                },
                CreateInputRelation::ForbiddenWhenPresent {
                    at: config_path("program"),
                    present: config_path("webhook_secret"),
                },
                CreateInputRelation::ForbiddenWhenPresent {
                    at: config_path("webhook_url"),
                    present: config_path("webhook_secret"),
                },
            ],
            Some(decision_suppression("cooling")),
        )
        .expect("notify create inputs and suppression metadata have a complete admission contract"),
    )
    .with_view_config(view_defaults([
        ("heading", Value::string("Latest notification")),
        (
            "fields",
            view_defaults([
                ("title", Value::array([Value::string("title")])),
                ("value", Value::array([Value::string("body")])),
            ]),
        ),
    ]))
}

pub(crate) fn agent_source() -> SpecSource<ExternalEffect> {
    let base_inlets = || {
        vec![
            required_inlet("turn", Flow::Stream(Shape::Any), true, "Turn"),
            required_inlet(
                "keys",
                Flow::Stream(Shape::Base(BaseShape::Bytes)),
                false,
                "Keys",
            )
            .with_direct_injection(),
            required_inlet(
                "control",
                Flow::Stream(open_object_shape()),
                false,
                "Control",
            ),
        ]
    };
    let fixed = PortSet::try_new(
        base_inlets(),
        vec![
            outlet("record", Flow::Stream(open_object_shape()), false, "Events"),
            outlet(
                "result",
                Flow::Stream(Shape::Var(Name::from_static("Result"))),
                true,
                "Result",
            ),
        ],
    )
    .expect("agent role names are distinct in each direction");
    let mut with_tools_inlets = base_inlets();
    with_tools_inlets.push(
        required_inlet(
            "tool_result",
            Flow::Stream(open_object_shape()),
            false,
            "Tool result",
        )
        .with_result(),
    );
    let tool_ports = PortSet::try_new(
        with_tools_inlets,
        vec![
            outlet("record", Flow::Stream(open_object_shape()), false, "Events"),
            outlet(
                "tool_request",
                Flow::Stream(open_object_shape()),
                false,
                "Tool request",
            ),
            outlet(
                "result",
                Flow::Stream(Shape::Var(Name::from_static("Result"))),
                true,
                "Result",
            ),
        ],
    )
    .expect("agent tool role names are distinct in each direction");
    let result_choice = FlowChoice::new(
        Side::Outlet,
        authored_port_id("result"),
        crate::agent_actor::RESULT.path(),
        crate::agent_actor::agent_result_kind_arms()
            .into_iter()
            .map(|(tag, shape)| (tag, Flow::Stream(shape)))
            .collect::<Vec<_>>(),
    );
    let requires = RequireRules::external(
        RequireRule::new(Capability::AgentHarness, Condition::Always),
        [RequireRule::new(
            Capability::Edit,
            Condition::ConfigPresent(config_path(crate::capability_config::FIELD).join_key("Edit")),
        )],
    );
    let effect = ExternalEffect::new(
        Durability::Durable,
        failed_stand_ins(
            EffectCtor::AgentInvoke,
            [
                EffectCtor::HarnessOpen,
                EffectCtor::HarnessSend,
                EffectCtor::Edit,
            ],
        ),
    );

    published_external_source(
        actor_label("Agent"),
        Description::from_static(
            "Run a harness session over pipes or a PTY.",
        ),
        PortRule::new(fixed, Box::new([]))
            .with_flow_choices(Box::new([result_choice.clone()]))
            .with_config_branch(
                config_path("tools").join_index(0),
                PortRule::new(tool_ports, Box::new([]))
                    .with_flow_choices(Box::new([result_choice])),
            ),
        requires,
        effect,
        ConfigSchema::try_from_create_parts(
            [
                described(
                    (
                        config_path("approval"),
                        optional_slot_in(
                            crate::approval_config::agent_approval_space(),
                            Value::string(crate::approval_config::APPROVAL_VALUES[0]),
                            None,
                        )
                        .preserving_omission()
                        .in_group("Effect policy"),
                    ),
                    "Require approval",
                    "Whether the harness step needs approval.",
                ),
                described(
                    (
                        config_path("result"),
                        optional_slot_in(
                            crate::agent_actor::RESULT.space(),
                            Value::string(crate::agent_actor::AgentResultKind::Text.as_str()),
                            None,
                        )
                        .preserving_omission(),
                    ),
                    "Result type",
                    "Selects the type of the result outlet.",
                ),
                starting(
                    described(
                        (
                            config_path("transport"),
                            ConfigSlot::try_new(
                                crate::agent_actor::TRANSPORT.space(),
                                Required::Omittable { absent: None },
                                None,
                            )
                            .expect("omittable session transport"),
                        ),
                        "Transport",
                        "Pipe or PTY. Uses the harness default, or pipe if none is set.",
                    ),
                    Value::string("pty"),
                ),
                described(
                    (
                        config_path("result_schema"),
                        ConfigSlot::try_new(
                            ConfigSpace::unconstrained(open_object_shape()),
                            Required::Omittable { absent: None },
                            None,
                        )
                        .expect("omittable result schema object"),
                    ),
                    "Result schema",
                    "For JSON results. The selected harness and transport must support schema enforcement.",
                ),
                described(
                    (
                        config_path("instructions"),
                        ConfigSlot::try_new(
                            ConfigSpace::unconstrained(Shape::Base(BaseShape::String)),
                            Required::Omittable { absent: None },
                            None,
                        )
                        .expect("omittable instructions text"),
                    ),
                    "Instructions",
                    "Text the harness receives when a session opens.",
                ),
                described(
                    (
                        config_path("model"),
                        ConfigSlot::try_new(
                            ConfigSpace::unconstrained(Shape::Base(BaseShape::String)),
                            Required::Omittable { absent: None },
                            None,
                        )
                        .expect("omittable model name"),
                    ),
                    "Model",
                    "Model name to pass to the harness when a session opens.",
                ),
                described(
                    (
                        config_path("working_folder"),
                        ConfigSlot::try_new(
                            ConfigSpace::unconstrained(Shape::Base(BaseShape::String)),
                            Required::Omittable { absent: None },
                            None,
                        )
                        .expect("omittable working folder path"),
                    ),
                    "Working folder",
                    "Absolute path to the folder the harness starts in and can write to. PTY only.",
                ),
                described(
                    (
                        config_path("terminal"),
                        optional_slot_in(
                            crate::agent_actor::TERMINAL.space(),
                            Value::string(circular_runtime::AgentTerminalName::TTY),
                            None,
                        )
                        .preserving_omission(),
                    ),
                    "Terminal",
                    "Terminal for PTY sessions. Use tty or the name of a terminal binding.",
                ),
                capabilities_slot(
                    crate::capability_config::PolicyDemand::AuthoredTools,
                    "Permissions for editing this agent's pipeline scope.",
                ),
                described(
                    mandatory_typed(&crate::agent_actor::HARNESS),
                    "Harness",
                    "The external harness to run.",
                ),
                described(
                    (
                        config_path("tools"),
                        optional_slot_in(
                            ConfigSpace::unconstrained(Shape::Any),
                            Value::array([]),
                            None,
                        )
                        .preserving_omission(),
                    ),
                    "Tools",
                    "Allowed Circular tools. PTY support depends on the harness.",
                ),
            ],
            [],
            [
                CreateInputRelation::RequiresValue {
                    at: config_path("result_schema"),
                    other: config_path("result"),
                    value: crate::agent_actor::AgentResultKind::Json.as_str(),
                },
                CreateInputRelation::StartsWhen {
                    at: config_path("transport"),
                    when: config_path("harness"),
                },
            ],
            None,
        )
        .expect("agent relations refer to declared config slots"),
    )
    .with_runtime_inlets(std::slice::from_ref(&AGENT_SESSION_INLET))
    .with_view_config(view_defaults([("heading", Value::string("Current work"))]))
}
