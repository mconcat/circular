use crate::actor_registry::ProductFactoryError;
use crate::config::ConfigRejection;
use circular_core::Value;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FailureDetail {
    code: &'static str,
    slot: Option<&'static str>,
}

impl FailureDetail {
    #[must_use]
    pub const fn new(code: &'static str, slot: Option<&'static str>) -> Self {
        Self { code, slot }
    }

    #[must_use]
    pub const fn code(self) -> &'static str {
        self.code
    }

    #[must_use]
    pub const fn slot(self) -> Option<&'static str> {
        self.slot
    }

    #[must_use]
    pub fn to_value(self) -> Value {
        Self::record_value(self.code, self.slot)
    }

    /// The same health detail for a code supplied by a recorded boundary event.
    #[must_use]
    pub fn record_value(code: impl Into<String>, slot: Option<&str>) -> Value {
        Value::object([
            ("code", Value::string(code)),
            ("slot", slot.map_or(Value::Null, Value::string)),
        ])
        .expect("code and slot are distinct fields")
    }
}

const fn at(code: &'static str, slot: &'static str) -> FailureDetail {
    FailureDetail::new(code, Some(slot))
}

const fn whole(code: &'static str) -> FailureDetail {
    FailureDetail::new(code, None)
}

impl FailureDetail {
    pub const SESSION_POLICY_PROTOCOL_VERSION_MISMATCH: Self =
        whole("session_policy.protocol_version_mismatch");
    pub const SESSION_POLICY_MISSING_READER: Self =
        at("session_policy.missing_reader", "requested_roles");
    pub const SESSION_POLICY_UNRESOLVED: Self = at("session_policy.unresolved", "target");
    pub const APPROVAL_TERMINAL_DECISION: Self = whole("approval.terminal_decision");
    pub const APPROVAL_NOT_PENDING: Self = whole("approval.not_pending");

    pub const RECORDED_PAYLOAD_UNSUPPORTED_VERSION: Self =
        whole("recorded_payload.unsupported_version");
    pub const RECORDED_PAYLOAD_INVALID_SHAPE_LENGTH: Self =
        whole("recorded_payload.invalid_shape_length");
    pub const RECORDED_PAYLOAD_INVALID_SHAPE: Self = whole("recorded_payload.invalid_shape");
    pub const RECORDED_PAYLOAD_NON_GROUND_SHAPE: Self = whole("recorded_payload.non_ground_shape");
    pub const RECORDED_PAYLOAD_MISSING_VALUE: Self = whole("recorded_payload.missing_value");
    pub const RECORDED_PAYLOAD_UNSUPPORTED_VALUE_VERSION: Self =
        whole("recorded_payload.unsupported_value_version");
    pub const EFFECT_RECORD_MISSING_ARRIVAL_IDENTITY: Self =
        whole("effect_record.missing_arrival_identity");
    pub const EFFECT_RECORD_UNNAMED_ACTOR: Self = whole("effect_record.unnamed_actor");
    pub const EFFECT_RECORD_EFFECT_ACTOR_MISMATCH: Self =
        whole("effect_record.effect_actor_mismatch");
    pub const EFFECT_RECORD_UNSUPPORTED_PAYLOAD_VERSION: Self =
        whole("effect_record.unsupported_payload_version");
    pub const EFFECT_RECORD_INVALID_CAUSAL_PARENT_COUNT: Self =
        whole("effect_record.invalid_causal_parent_count");
    pub const EFFECT_RECORD_RECEIVE_BINDING_MISMATCH: Self =
        whole("effect_record.receive_binding_mismatch");
    pub const EFFECT_RECORD_RECEIVE_CURSOR_MISMATCH: Self =
        whole("effect_record.receive_cursor_mismatch");
    pub const EFFECT_RECORD_RESULT_REQUEST_MISMATCH: Self =
        whole("effect_record.result_request_mismatch");
    pub const EFFECT_RECORD_ACKNOWLEDGEMENT_MISMATCH: Self =
        whole("effect_record.acknowledgement_mismatch");
    pub const EFFECT_RECORD_HARNESS_MISMATCH: Self = whole("effect_record.harness_mismatch");
    pub const EFFECT_PROJECTION_PROGRESS_NOT_OBJECT: Self =
        whole("effect_projection.progress_not_object");
    pub const EFFECT_PROJECTION_APPROVAL_RESULT_MISMATCH: Self =
        whole("effect_projection.approval_result_mismatch");
    pub const EFFECT_PROJECTION_INVALID_EFFECT_KEY: Self =
        whole("effect_projection.invalid_effect_key");

    #[must_use]
    pub fn payload(error: &circular_protocol::declaration_payload::PayloadRejection) -> Self {
        use circular_protocol::declaration_payload::PayloadRejection as E;
        match error {
            E::Codec(error) => Self::codec(error),
            E::NotAnObject => whole("payload.not_an_object"),
            E::MissingKey(key) => at("payload.missing_key", key),
            E::UnknownKey(_) => whole("payload.unknown_key"),
            E::WrongCarrier { key } => at("payload.wrong_carrier", key),
            E::UnknownArm { .. } => whole("payload.unknown_arm"),
            E::ArmNotAdmitted => whole("payload.arm_not_admitted"),
            E::NotCanonical { key } => at("payload.not_canonical", key),
            E::KeyDisagreesWithDeclaration => whole("payload.key_disagrees_with_declaration"),
            E::BeyondWidth { key } => at("payload.beyond_width", key),
            E::ReservedLocalSpelling => whole("payload.reserved_local_spelling"),
        }
    }

    #[must_use]
    pub fn approval_payload(
        error: &circular_protocol::approval_payload::ApprovalPayloadRejection,
    ) -> Self {
        use circular_protocol::approval_payload::ApprovalPayloadRejection as E;
        match error {
            E::Codec(error) => Self::codec(error),
            E::Wire(error) => Self::payload(&error.clone().into()),
            E::WrongCarrier(key) => at("approval_payload.wrong_carrier", key),
            E::UnknownTag { field, .. } => at("approval_payload.unknown_tag", field),
            E::WrongUuidLength(_) => whole("approval_payload.wrong_uuid_length"),
            E::Scope => whole("approval_payload.scope"),
        }
    }

    #[must_use]
    pub fn lifecycle_payload(
        error: &circular_protocol::lifecycle_payload::LifecyclePayloadRejection,
    ) -> Self {
        use circular_protocol::lifecycle_payload::LifecyclePayloadRejection as E;
        match error {
            E::MalformedValue => whole("lifecycle_payload.malformed_value"),
            E::NotObject => whole("lifecycle_payload.not_object"),
            E::UnknownField(_) => whole("lifecycle_payload.unknown_field"),
            E::InvalidResult => whole("lifecycle_payload.invalid_result"),
        }
    }

    #[must_use]
    pub fn outcome_codec(error: &circular_runtime::OutcomeCodecError) -> Self {
        use circular_runtime::OutcomeCodecError as E;
        match error {
            E::Malformed(error) => Self::term_codec(error),
            E::LengthOverflow { position } => at("outcome_codec.length_overflow", position),
        }
    }

    #[must_use]
    pub fn term_codec(error: &circular_runtime::TermCodecError) -> Self {
        use circular_runtime::TermCodecError as E;
        match error {
            E::Empty => whole("term_codec.empty"),
            E::UnknownVersion { .. } => whole("term_codec.unknown_version"),
            E::UnknownTag { position, .. } => at("term_codec.unknown_tag", position),
            E::LengthOverflow => whole("term_codec.length_overflow"),
            E::Truncated { position } => at("term_codec.truncated", position),
            E::TrailingBytes { .. } => whole("term_codec.trailing_bytes"),
            E::RejectedByConstructor { position } => {
                at("term_codec.rejected_by_constructor", position)
            }
        }
    }

    #[must_use]
    pub fn codec(error: &circular_core::CodecError) -> Self {
        use circular_core::CodecError as E;
        match error {
            E::Truncated => whole("codec.truncated"),
            E::TrailingBytes => whole("codec.trailing_bytes"),
            E::UnknownTag(_) => whole("codec.unknown_tag"),
            E::InvalidBooleanBody(_) => whole("codec.invalid_boolean_body"),
            E::NonDesignatedNan(_) => whole("codec.non_designated_nan"),
            E::InvalidUtf8 => whole("codec.invalid_utf8"),
            E::ObjectKeyOrder => whole("codec.object_key_order"),
            E::UnsupportedFormatVersion(_) => whole("codec.unsupported_format_version"),
            E::FrameLengthMismatch => whole("codec.frame_length_mismatch"),
            E::CeilingExceeded(_) => whole("codec.ceiling_exceeded"),
        }
    }
}

impl ProductFactoryError {
    #[must_use]
    pub fn detail(&self) -> FailureDetail {
        use crate::agent_actor::AgentFactoryError as Agent;
        use crate::alert_actor::AlertFactoryError as Alert;
        use crate::debounce::DebounceFactoryError as Debounce;
        use crate::file_actor::FileFactoryError as File;
        use crate::fixture_panic::FixturePanicConfigError as FixturePanic;
        use crate::notify_actor::NotifyFactoryError as Notify;
        use crate::replicator_actor::{
            ReplicatorFactoryError as Replicator, ReplicatorRoutingError as Routing,
        };
        use crate::request_actor::RequestFactoryError as Request;
        use crate::route_config::RouteConfigError as Route;
        use crate::text_actor::TextFactoryError as Text;
        use crate::timer_actor::TimerFactoryError as Timer;
        use crate::tool_executor_actor::ToolExecutorFactoryError as ToolExecutor;
        match self {
            Self::EmptyConfig(crate::EmptyConfigFactoryError::NonEmptyConfig) => {
                whole("empty_config.non_empty_config")
            }
            Self::Route(error) => match error {
                Route::NotAnObject => whole("route.not_an_object"),
                Route::MissingAt => at("route.missing_at", "at"),
                Route::At(_) => at("route.at", "at"),
                Route::MissingCases => at("route.missing_cases", "cases"),
                Route::CasesNotAnObject => at("route.cases_not_an_object", "cases"),
                Route::Cases(_) => at("route.cases", "cases"),
            },
            Self::Debounce(error) => match error {
                Debounce::InvalidConfig => whole("debounce.invalid_config"),
                Debounce::Config(rejection) => match rejection {
                    ConfigRejection::NotObject(_) => whole("debounce.invalid_config"),
                    ConfigRejection::Unknown { .. } => {
                        FailureDetail::new("debounce.unexpected_config_key", rejection.slot())
                    }
                    ConfigRejection::Missing("quiet_window") => {
                        at("debounce.missing_quiet_window", "quiet_window")
                    }
                    ConfigRejection::Slot {
                        slot: "quiet_window",
                        ..
                    } => at("debounce.quiet_window", "quiet_window"),
                    ConfigRejection::Missing(slot) | ConfigRejection::Slot { slot, .. } => {
                        at("debounce.invalid_config", slot)
                    }
                },
            },
            Self::Agent(error) => match error {
                Agent::InvalidConfig { slot } => FailureDetail::new("agent.invalid_config", *slot),
                Agent::Config(rejection) => match rejection {
                    ConfigRejection::NotObject(_) => whole("agent.invalid_config"),
                    ConfigRejection::Unknown { .. } => {
                        FailureDetail::new("agent.invalid_config", rejection.slot())
                    }
                    ConfigRejection::Missing(slot) | ConfigRejection::Slot { slot, .. } => {
                        match *slot {
                            "harness" => at("agent.invalid_harness", "harness"),
                            crate::agent_actor::AGENT_RESULT_FIELD => at(
                                "agent.invalid_result_kind",
                                crate::agent_actor::AGENT_RESULT_FIELD,
                            ),
                            other => at("agent.invalid_config", other),
                        }
                    }
                },
                Agent::InvalidTools => at("agent.invalid_tools", "tools"),
                Agent::InvalidWorkingFolder => at("agent.invalid_working_folder", "working_folder"),
                Agent::InvalidTurnShape => whole("agent.invalid_turn_shape"),
                Agent::MissingGrant => whole("agent.missing_grant"),
            },
            Self::ToolExecutor(error) => match error {
                ToolExecutor::InvalidConfig { slot } => {
                    FailureDetail::new("tool_executor.invalid_config", *slot)
                }
                ToolExecutor::Config(rejection) => {
                    FailureDetail::new("tool_executor.invalid_config", rejection.slot())
                }
                ToolExecutor::DuplicateTool => at("tool_executor.duplicate_tool", "tools"),
                ToolExecutor::InvalidTool => at("tool_executor.invalid_tool", "tools"),
                ToolExecutor::InvalidTemplate => at("tool_executor.invalid_template", "tools"),
            },
            Self::File(error) => match error {
                File::InvalidConfig => whole("file.invalid_config"),
                File::Config(rejection) => match rejection {
                    ConfigRejection::NotObject(_) => whole("file.invalid_config"),
                    ConfigRejection::Unknown { .. } => {
                        FailureDetail::new("file.unexpected_key", rejection.slot())
                    }
                    ConfigRejection::Missing("path") => at("file.missing_path", "path"),
                    ConfigRejection::Missing(slot) | ConfigRejection::Slot { slot, .. } => {
                        at("file.invalid_config", slot)
                    }
                },
                File::InvalidPathType => at("file.invalid_path_type", "path"),
                File::EmptyPath => at("file.empty_path", "path"),
                File::InvalidPath(_) => at("file.invalid_path", "path"),
                File::PollOutsideTail => at("file.poll_outside_tail", "poll"),
                File::InvalidPoll => at("file.invalid_poll", "poll"),
            },
            Self::Request(error) => match error {
                Request::InvalidConfig { slot } => {
                    FailureDetail::new("request.invalid_config", *slot)
                }
                Request::Config(rejection) => match rejection {
                    ConfigRejection::NotObject(_) => whole("request.invalid_config"),
                    ConfigRejection::Unknown { .. } => {
                        FailureDetail::new("request.unexpected_key", rejection.slot())
                    }
                    ConfigRejection::Missing("method") => at("request.missing_method", "method"),
                    ConfigRejection::Missing("url") => at("request.missing_url", "url"),
                    ConfigRejection::Missing(slot) | ConfigRejection::Slot { slot, .. } => {
                        at("request.invalid_config", slot)
                    }
                },
                Request::InvalidUrlType => at("request.invalid_url_type", "url"),
                Request::InvalidUrl(_) => at("request.invalid_url", "url"),
                Request::InvalidHeadersType => at("request.invalid_headers_type", "headers"),
                Request::InvalidHeaderEntry { .. } => at("request.invalid_header_entry", "headers"),
                Request::UnexpectedHeaderKey { .. } => {
                    at("request.unexpected_header_key", "headers")
                }
                Request::MissingHeaderName { .. } => at("request.missing_header_name", "headers"),
                Request::InvalidHeaderNameType { .. } => {
                    at("request.invalid_header_name_type", "headers")
                }
                Request::MissingHeaderValueOrSecret { .. } => {
                    at("request.missing_header_value_or_secret", "headers")
                }
                Request::ConflictingHeaderValueAndSecret { .. } => {
                    at("request.conflicting_header_value_and_secret", "headers")
                }
                Request::InvalidHeaderValueType { .. } => {
                    at("request.invalid_header_value_type", "headers")
                }
                Request::InvalidHeaderSecretType { .. } => {
                    at("request.invalid_header_secret_type", "headers")
                }
                Request::InvalidHeader { .. } => at("request.invalid_header", "headers"),
            },
            Self::Notify(error) => match error {
                Notify::InvalidConfig { slot } => {
                    FailureDetail::new("notify.invalid_config", *slot)
                }
                Notify::Config(rejection) => {
                    FailureDetail::new("notify.invalid_config", rejection.slot())
                }
                Notify::MissingSink => whole("notify.missing_sink"),
                Notify::ConflictingSink { slot } => {
                    FailureDetail::new("notify.conflicting_sink", Some(*slot))
                }
                Notify::InvalidProgram => at("notify.invalid_program", "program"),
                Notify::InvalidWebhookUrl => at("notify.invalid_webhook_url", "webhook_url"),
                Notify::InvalidWebhookSecret => {
                    at("notify.invalid_webhook_secret", "webhook_secret")
                }
            },
            Self::Timer(error) => match error {
                Timer::InvalidConfig => whole("timer.invalid_config"),
                Timer::Config(rejection) => match rejection {
                    ConfigRejection::NotObject(_) => whole("timer.invalid_config"),
                    ConfigRejection::Unknown { .. } => {
                        FailureDetail::new("timer.unexpected_config_key", rejection.slot())
                    }
                    ConfigRejection::Missing("every") => at("timer.missing_every", "every"),
                    ConfigRejection::Slot { slot: "every", .. } => at("timer.every", "every"),
                    ConfigRejection::Missing(slot) | ConfigRejection::Slot { slot, .. } => {
                        at("timer.invalid_config", slot)
                    }
                },
            },
            Self::Text(error) => match error {
                Text::InvalidConfig => whole("text.invalid_config"),
                Text::InvalidJson => at("text.invalid_json", "text"),
                Text::Config(rejection) => match rejection {
                    ConfigRejection::NotObject(_) => whole("text.invalid_config"),
                    ConfigRejection::Unknown { .. } => {
                        FailureDetail::new("text.unexpected_config_key", rejection.slot())
                    }
                    ConfigRejection::Missing("text") => at("text.missing_text", "text"),
                    ConfigRejection::Missing(slot) | ConfigRejection::Slot { slot, .. } => {
                        at("text.invalid_config", slot)
                    }
                },
            },
            Self::Alert(error) => match error {
                Alert::InvalidConfig => whole("alert.invalid_config"),
                Alert::Predicate(_) => at("alert.predicate", "predicate"),
                Alert::Config(rejection) => match rejection {
                    ConfigRejection::NotObject(_) => whole("alert.invalid_config"),
                    ConfigRejection::Unknown { .. } => {
                        FailureDetail::new("alert.unexpected_config_key", rejection.slot())
                    }
                    ConfigRejection::Missing(slot) => at("alert.missing_delay", slot),
                    ConfigRejection::Slot { slot, .. } => at("alert.delay", slot),
                },
                Alert::PredicateKindSplit(_) => at("alert.predicate_kind_split", "predicate"),
            },
            Self::Replicator(error) => match error {
                Replicator::Routing(routing) => match routing {
                    Routing::NotAnObject => whole("replicator.routing"),
                    Routing::MissingAt | Routing::At(_) => at("replicator.routing", "at"),
                    Routing::MissingTtl
                    | Routing::TtlNotAnInteger
                    | Routing::TtlNegative { .. }
                    | Routing::TtlZero => at("replicator.routing", "ttl"),
                },
                Replicator::Capacity(
                    ConfigRejection::Missing(_) | ConfigRejection::NotObject(_),
                ) => at("replicator.missing_capacity", "capacity"),
                Replicator::Capacity(_) => at("replicator.capacity", "capacity"),
                Replicator::NoAuthority => whole("replicator.no_authority"),
            },
            Self::FoldMismatch(_) => whole("fold_mismatch.rejected"),
            Self::FixturePanic(error) => match error {
                FixturePanic::NotAnObject => whole("fixture_panic.not_an_object"),
                FixturePanic::MissingPanicAfter => {
                    at("fixture_panic.missing_panic_after", "panic_after")
                }
                FixturePanic::NotAnInteger => at("fixture_panic.not_an_integer", "panic_after"),
                FixturePanic::Negative => at("fixture_panic.negative", "panic_after"),
                FixturePanic::Zero => at("fixture_panic.zero", "panic_after"),
            },
            Self::Otlp(error) => FailureDetail::new("otlp.rejected", error.slot),
            Self::Webhook(error) => FailureDetail::new("webhook.rejected", error.slot),
        }
    }
}

