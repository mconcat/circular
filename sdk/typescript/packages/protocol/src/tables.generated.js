/*! Generated from the Rust declarations by crates/engine/src/closed_tables.rs. Do not edit.
 * Regenerate: cargo run --locked -p engine --example closed_tables */
export const ActorType = [
  {
    "name": "route",
    "tag": 0
  },
  {
    "name": "fixture_input",
    "tag": 1
  },
  {
    "name": "fixture_map",
    "tag": 2
  },
  {
    "name": "fixture_filter",
    "tag": 3
  },
  {
    "name": "fixture_tap",
    "tag": 4
  },
  {
    "name": "fixture_project_output",
    "tag": 5
  },
  {
    "name": "editable_counter",
    "tag": 6
  },
  {
    "name": "editable_aux",
    "tag": 7
  },
  {
    "name": "editable_scope_probe",
    "tag": 8
  },
  {
    "name": "pipeline_actor",
    "tag": 9
  },
  {
    "name": "debounce",
    "tag": 10
  },
  {
    "name": "alert",
    "tag": 12
  },
  {
    "name": "tap",
    "tag": 25
  },
  {
    "name": "input",
    "tag": 26
  },
  {
    "name": "output",
    "tag": 27
  },
  {
    "name": "replicator",
    "tag": 28
  },
  {
    "name": "agent",
    "tag": 29
  },
  {
    "name": "timer",
    "tag": 39
  },
  {
    "name": "tool_executor",
    "tag": 42
  },
  {
    "name": "notify",
    "tag": 45
  },
  {
    "name": "fixture_panic",
    "tag": 56
  },
  {
    "name": "request",
    "tag": 57
  },
  {
    "name": "file",
    "tag": 58
  },
  {
    "name": "otlp",
    "tag": 60
  },
  {
    "name": "match",
    "tag": 61
  },
  {
    "name": "form",
    "tag": 64
  },
  {
    "name": "webhook",
    "tag": 66
  },
  {
    "name": "text",
    "tag": 67
  }
];
export const Partition = [
  {
    "name": "SessionMechanics",
    "tag": 1
  },
  {
    "name": "Declaration",
    "tag": 2
  },
  {
    "name": "Query",
    "tag": 3
  },
  {
    "name": "Subscription",
    "tag": 4
  },
  {
    "name": "EventInjection",
    "tag": 5
  },
  {
    "name": "LedgerTransition",
    "tag": 6
  },
  {
    "name": "ReplayControl",
    "tag": 8
  },
  {
    "name": "Experimental",
    "tag": 9
  },
  {
    "name": "Lifecycle",
    "tag": 11
  }
];
export const RESERVED_CAPABILITY_PARTITION_TAG = 10;
export const StableVerb = [
  {
    "body": "Value",
    "name": "Hello",
    "partition": "SessionMechanics",
    "tag": 1
  },
  {
    "body": "Value",
    "name": "HelloAck",
    "partition": "SessionMechanics",
    "tag": 2
  },
  {
    "body": "Absent",
    "name": "Goodbye",
    "partition": "SessionMechanics",
    "tag": 3
  },
  {
    "body": "Value",
    "name": "Edit",
    "partition": "Declaration",
    "tag": 87
  },
  {
    "body": "Value",
    "name": "UpsertActor",
    "partition": "Declaration",
    "tag": 8
  },
  {
    "body": "Value",
    "name": "RetireActor",
    "partition": "Declaration",
    "tag": 9
  },
  {
    "body": "Value",
    "name": "UpsertEdge",
    "partition": "Declaration",
    "tag": 10
  },
  {
    "body": "Value",
    "name": "RetireEdge",
    "partition": "Declaration",
    "tag": 11
  },
  {
    "body": "Value",
    "name": "UpsertScope",
    "partition": "Declaration",
    "tag": 12
  },
  {
    "body": "Value",
    "name": "RetireScope",
    "partition": "Declaration",
    "tag": 13
  },
  {
    "body": "Value",
    "name": "MoveToScope",
    "partition": "Declaration",
    "tag": 80
  },
  {
    "body": "Value",
    "name": "UpsertExportMount",
    "partition": "Declaration",
    "tag": 14
  },
  {
    "body": "Value",
    "name": "RetireExportMount",
    "partition": "Declaration",
    "tag": 15
  },
  {
    "body": "Value",
    "name": "UpsertAnnotation",
    "partition": "Declaration",
    "tag": 16
  },
  {
    "body": "Value",
    "name": "RetireAnnotation",
    "partition": "Declaration",
    "tag": 17
  },
  {
    "body": "Value",
    "name": "SetPresentation",
    "partition": "Declaration",
    "tag": 18
  },
  {
    "body": "Value",
    "name": "SetFlags",
    "partition": "Declaration",
    "tag": 19
  },
  {
    "body": "Value",
    "name": "UpsertTemplate",
    "partition": "Declaration",
    "tag": 83
  },
  {
    "body": "Value",
    "name": "RetireTemplate",
    "partition": "Declaration",
    "tag": 84
  },
  {
    "body": "Value",
    "name": "CommandResult",
    "partition": "Declaration",
    "tag": 21
  },
  {
    "body": "Value",
    "name": "Query",
    "partition": "Query",
    "tag": 22
  },
  {
    "body": "Value",
    "name": "QueryResult",
    "partition": "Query",
    "tag": 23
  },
  {
    "body": "Absent",
    "name": "QueryClose",
    "partition": "Query",
    "tag": 85
  },
  {
    "body": "Value",
    "name": "Subscribe",
    "partition": "Subscription",
    "tag": 24
  },
  {
    "body": "Value",
    "name": "SubscribeAck",
    "partition": "Subscription",
    "tag": 25
  },
  {
    "body": "Value",
    "name": "Credit",
    "partition": "Subscription",
    "tag": 26
  },
  {
    "body": "Absent",
    "name": "Unsubscribe",
    "partition": "Subscription",
    "tag": 27
  },
  {
    "body": "Value",
    "name": "Frame",
    "partition": "Subscription",
    "tag": 28
  },
  {
    "body": "Value",
    "name": "SubscriptionEnded",
    "partition": "Subscription",
    "tag": 29
  },
  {
    "body": "Value",
    "name": "Inject",
    "partition": "EventInjection",
    "tag": 30
  },
  {
    "body": "Value",
    "name": "InjectAck",
    "partition": "EventInjection",
    "tag": 31
  },
  {
    "body": "Value",
    "name": "TypeKeys",
    "partition": "EventInjection",
    "tag": 92
  },
  {
    "body": "Value",
    "name": "TypeKeysAck",
    "partition": "EventInjection",
    "tag": 93
  },
  {
    "body": "Value",
    "name": "ResizeTerminal",
    "partition": "EventInjection",
    "tag": 94
  },
  {
    "body": "Value",
    "name": "ResizeTerminalAck",
    "partition": "EventInjection",
    "tag": 95
  },
  {
    "body": "Value",
    "name": "ApprovalDecide",
    "partition": "LedgerTransition",
    "tag": 32
  },
  {
    "body": "Value",
    "name": "SetObservationControl",
    "partition": "LedgerTransition",
    "tag": 33
  },
  {
    "body": "Value",
    "name": "TransitionResult",
    "partition": "LedgerTransition",
    "tag": 34
  },
  {
    "body": "Value",
    "name": "SetAgentHarness",
    "partition": "LedgerTransition",
    "tag": 86
  },
  {
    "body": "Value",
    "name": "CreatePipeline",
    "partition": "LedgerTransition",
    "tag": 88
  },
  {
    "body": "Value",
    "name": "RenamePipeline",
    "partition": "LedgerTransition",
    "tag": 89
  },
  {
    "body": "Value",
    "name": "RetirePipeline",
    "partition": "LedgerTransition",
    "tag": 90
  },
  {
    "body": "Value",
    "name": "SetAgentTerminal",
    "partition": "LedgerTransition",
    "tag": 91
  },
  {
    "body": "Value",
    "name": "ReplayStart",
    "partition": "ReplayControl",
    "tag": 41
  },
  {
    "body": "Value",
    "name": "ReplayRewind",
    "partition": "ReplayControl",
    "tag": 42
  },
  {
    "body": "Absent",
    "name": "ReplayEnd",
    "partition": "ReplayControl",
    "tag": 43
  },
  {
    "body": "Value",
    "name": "ReplayResult",
    "partition": "ReplayControl",
    "tag": 44
  },
  {
    "body": "Value",
    "name": "Resume",
    "partition": "Lifecycle",
    "tag": 77
  },
  {
    "body": "Value",
    "name": "Pause",
    "partition": "Lifecycle",
    "tag": 78
  },
  {
    "body": "Value",
    "name": "LifecycleResult",
    "partition": "Lifecycle",
    "tag": 79
  }
];
export const RESERVED_CAPABILITY_VERB_TAG_FIRST = 45;
export const RESERVED_CAPABILITY_VERB_TAG_COUNT = 32;
export const DeclarationCommand = [
  "Edit",
  "UpsertActor",
  "RetireActor",
  "UpsertEdge",
  "RetireEdge",
  "UpsertScope",
  "RetireScope",
  "MoveToScope",
  "UpsertExportMount",
  "RetireExportMount",
  "UpsertAnnotation",
  "RetireAnnotation",
  "SetPresentation",
  "SetFlags",
  "UpsertTemplate",
  "RetireTemplate"
];
export const ContentKind = [
  "UpsertActor",
  "RetireActor",
  "UpsertEdge",
  "RetireEdge",
  "UpsertScope",
  "RetireScope",
  "MoveToScope",
  "UpsertExportMount",
  "RetireExportMount",
  "UpsertAnnotation",
  "RetireAnnotation",
  "SetPresentation",
  "SetFlags",
  "UpsertTemplate",
  "RetireTemplate",
  "ReplaceAuthoringEnvironment"
];
export const HarnessRotation = [
  "on_limit",
  "round_robin"
];
export const HarnessLoginStatus = [
  "logged_in",
  "not_logged_in",
  "unknown"
];
export const HarnessLoginReason = [
  "confirmed",
  "authentication_required",
  "not_checked",
  "check_not_declared",
  "program_unavailable",
  "home_unavailable",
  "boundary_unavailable",
  "output_incomplete",
  "check_failed",
  "deadline_exceeded",
  "interrupted"
];
export const HarnessVersionStatus = [
  "compatible",
  "unsupported",
  "unknown"
];
export const AccountStatus = [
  "available",
  "quota_exhausted",
  "authentication_required",
  "query_failed",
  "request_limited"
];
export const SESSION_EVENT_FORMS = [
  {
    "fields": [
      {
        "about": "True if the terminal's input line holds input that has not been submitted or cleared.",
        "name": "dirty",
        "shape": "bool"
      }
    ],
    "kind": "input_line"
  }
];
export const RejectionReason = [
  {
    "codes": {
      "Declaration": 1,
      "EventInjection": 1,
      "Experimental": 1,
      "LedgerTransition": 1,
      "Lifecycle": 1,
      "Query": 1,
      "ReplayControl": 1,
      "SessionMechanics": 1,
      "Subscription": 1
    },
    "name": "Malformed"
  },
  {
    "codes": {
      "Declaration": 2,
      "EventInjection": 2,
      "Experimental": 2,
      "LedgerTransition": 2,
      "Query": 2,
      "ReplayControl": 2,
      "SessionMechanics": 2,
      "Subscription": 2
    },
    "name": "Unresolved"
  },
  {
    "codes": {
      "Declaration": 3,
      "EventInjection": 3,
      "Experimental": 3,
      "LedgerTransition": 3,
      "Lifecycle": 1,
      "Query": 3,
      "ReplayControl": 3,
      "SessionMechanics": 3,
      "Subscription": 3
    },
    "name": "MalformedPayload"
  },
  {
    "codes": {
      "Declaration": 4,
      "EventInjection": 4,
      "Experimental": 4,
      "LedgerTransition": 4,
      "Lifecycle": 10,
      "Query": 4,
      "ReplayControl": 4,
      "SessionMechanics": 4,
      "Subscription": 4
    },
    "name": "HelloRequired"
  },
  {
    "codes": {
      "Declaration": 5,
      "EventInjection": 5,
      "Experimental": 5,
      "LedgerTransition": 5,
      "Lifecycle": 11,
      "Query": 5,
      "ReplayControl": 5,
      "SessionMechanics": 5,
      "Subscription": 5
    },
    "name": "SessionClosed"
  },
  {
    "codes": {
      "Declaration": 6,
      "EventInjection": 6,
      "Experimental": 6,
      "LedgerTransition": 6,
      "Query": 6,
      "ReplayControl": 6,
      "SessionMechanics": 6,
      "Subscription": 6
    },
    "name": "UnexpectedHello"
  },
  {
    "codes": {
      "Declaration": 7,
      "EventInjection": 7,
      "Experimental": 7,
      "LedgerTransition": 7,
      "Lifecycle": 12,
      "Query": 7,
      "ReplayControl": 7,
      "SessionMechanics": 7,
      "Subscription": 7
    },
    "name": "OutboundOnly"
  },
  {
    "codes": {
      "Declaration": 8,
      "EventInjection": 8,
      "Experimental": 8,
      "LedgerTransition": 8,
      "Lifecycle": 13,
      "Query": 8,
      "ReplayControl": 8,
      "SessionMechanics": 8,
      "Subscription": 8
    },
    "name": "RoleInsufficient"
  },
  {
    "codes": {
      "Declaration": 9,
      "EventInjection": 9,
      "Experimental": 9,
      "LedgerTransition": 9,
      "Query": 9,
      "ReplayControl": 9,
      "SessionMechanics": 9,
      "Subscription": 9
    },
    "name": "ProtocolVersionMismatch"
  },
  {
    "codes": {
      "Declaration": 10,
      "EventInjection": 10,
      "Experimental": 10,
      "LedgerTransition": 10,
      "Query": 10,
      "ReplayControl": 10,
      "SessionMechanics": 10,
      "Subscription": 10
    },
    "name": "IncompleteFeatures"
  },
  {
    "codes": {
      "Declaration": 11,
      "EventInjection": 11,
      "Experimental": 11,
      "LedgerTransition": 11,
      "Query": 11,
      "ReplayControl": 11,
      "SessionMechanics": 11,
      "Subscription": 11
    },
    "name": "OwnerLocalRequired"
  },
  {
    "codes": {
      "Declaration": 15,
      "EventInjection": 15,
      "Experimental": 15,
      "LedgerTransition": 15,
      "Query": 15,
      "ReplayControl": 15,
      "SessionMechanics": 15,
      "Subscription": 15
    },
    "name": "EntropyUnavailable"
  },
  {
    "codes": {
      "Declaration": 16,
      "EventInjection": 16,
      "Experimental": 16,
      "LedgerTransition": 16,
      "Query": 16,
      "ReplayControl": 16,
      "SessionMechanics": 16,
      "Subscription": 16
    },
    "name": "GrantedUnrequestedRole"
  },
  {
    "codes": {
      "Declaration": 17,
      "EventInjection": 17,
      "Experimental": 17,
      "LedgerTransition": 17,
      "Lifecycle": 14,
      "Query": 17,
      "ReplayControl": 17,
      "SessionMechanics": 17,
      "Subscription": 17
    },
    "name": "LiveCorrelationUnavailable"
  },
  {
    "codes": {
      "Declaration": 19,
      "EventInjection": 19,
      "Experimental": 19,
      "LedgerTransition": 19,
      "Lifecycle": 15,
      "Query": 19,
      "ReplayControl": 19,
      "SessionMechanics": 19,
      "Subscription": 19
    },
    "name": "QueryResultEncodingFailed"
  },
  {
    "codes": {
      "Declaration": 20,
      "EventInjection": 20,
      "Experimental": 20,
      "LedgerTransition": 20,
      "Query": 20,
      "ReplayControl": 20,
      "SessionMechanics": 20,
      "Subscription": 20
    },
    "name": "NoStandingPipeline"
  },
  {
    "codes": {
      "Declaration": 21,
      "EventInjection": 21,
      "Experimental": 21,
      "LedgerTransition": 21,
      "Query": 21,
      "ReplayControl": 21,
      "SessionMechanics": 21,
      "Subscription": 21
    },
    "name": "InputNotAccepted"
  },
  {
    "codes": {
      "Declaration": 22,
      "EventInjection": 22,
      "Experimental": 22,
      "LedgerTransition": 22,
      "Query": 22,
      "ReplayControl": 22,
      "SessionMechanics": 22,
      "Subscription": 22
    },
    "name": "ActivationFailed"
  },
  {
    "codes": {
      "Declaration": 23,
      "EventInjection": 23,
      "Experimental": 23,
      "LedgerTransition": 23,
      "Query": 23,
      "ReplayControl": 23,
      "SessionMechanics": 23,
      "Subscription": 23
    },
    "name": "ArrivalRecorderStopped"
  },
  {
    "codes": {
      "Declaration": 24,
      "EventInjection": 24,
      "Experimental": 24,
      "LedgerTransition": 24,
      "Query": 24,
      "ReplayControl": 24,
      "SessionMechanics": 24,
      "Subscription": 24
    },
    "name": "RevisionAdoptionFailed"
  },
  {
    "codes": {
      "Declaration": 26,
      "EventInjection": 26,
      "Experimental": 26,
      "LedgerTransition": 26,
      "Query": 26,
      "ReplayControl": 26,
      "SessionMechanics": 26,
      "Subscription": 26
    },
    "name": "RevisionConflict"
  },
  {
    "codes": {
      "Declaration": 28,
      "EventInjection": 28,
      "Experimental": 28,
      "LedgerTransition": 28,
      "Query": 28,
      "ReplayControl": 28,
      "SessionMechanics": 28,
      "Subscription": 28
    },
    "name": "JournalFormatRejected"
  },
  {
    "codes": {
      "Declaration": 29,
      "EventInjection": 29,
      "Experimental": 29,
      "LedgerTransition": 29,
      "Query": 29,
      "ReplayControl": 29,
      "SessionMechanics": 29,
      "Subscription": 29
    },
    "name": "ClosedByClient"
  },
  {
    "codes": {
      "Declaration": 30,
      "EventInjection": 30,
      "Experimental": 30,
      "LedgerTransition": 30,
      "Query": 30,
      "ReplayControl": 30,
      "SessionMechanics": 30,
      "Subscription": 30
    },
    "name": "RecoveryFailed"
  },
  {
    "codes": {
      "Declaration": 31,
      "EventInjection": 31,
      "Experimental": 31,
      "LedgerTransition": 31,
      "Query": 31,
      "ReplayControl": 31,
      "SessionMechanics": 31,
      "Subscription": 31
    },
    "name": "EndedBeforeAnswering"
  },
  {
    "codes": {
      "Declaration": 32,
      "EventInjection": 32,
      "Experimental": 32,
      "LedgerTransition": 32,
      "Query": 32,
      "ReplayControl": 32,
      "SessionMechanics": 32,
      "Subscription": 32
    },
    "name": "BypassUnsupported"
  },
  {
    "codes": {
      "Declaration": 33,
      "EventInjection": 33,
      "Experimental": 33,
      "LedgerTransition": 33,
      "Query": 33,
      "ReplayControl": 33,
      "SessionMechanics": 33,
      "Subscription": 33
    },
    "name": "SubscriptionFailed"
  },
  {
    "codes": {
      "Declaration": 34,
      "EventInjection": 34,
      "Experimental": 34,
      "LedgerTransition": 34,
      "Query": 34,
      "ReplayControl": 34,
      "SessionMechanics": 34,
      "Subscription": 34
    },
    "name": "InputStopping"
  },
  {
    "codes": {
      "Declaration": 35,
      "EventInjection": 35,
      "Experimental": 35,
      "LedgerTransition": 35,
      "Query": 35,
      "ReplayControl": 35,
      "SessionMechanics": 35,
      "Subscription": 35
    },
    "name": "InputRetired"
  },
  {
    "codes": {
      "Declaration": 36,
      "EventInjection": 36,
      "Experimental": 36,
      "LedgerTransition": 36,
      "Query": 36,
      "ReplayControl": 36,
      "SessionMechanics": 36,
      "Subscription": 36
    },
    "name": "HarnessTransportUnsupported"
  },
  {
    "codes": {
      "Declaration": 37,
      "EventInjection": 37,
      "Experimental": 37,
      "LedgerTransition": 37,
      "Query": 37,
      "ReplayControl": 37,
      "SessionMechanics": 37,
      "Subscription": 37
    },
    "name": "HarnessConfigUnsupported"
  },
  {
    "codes": {
      "Declaration": 6401,
      "EventInjection": 6401,
      "Experimental": 6401,
      "LedgerTransition": 6401,
      "Query": 6401,
      "ReplayControl": 6401,
      "SessionMechanics": 6401,
      "Subscription": 6401
    },
    "name": "UnknownHarness"
  },
  {
    "codes": {
      "Declaration": 6402,
      "EventInjection": 6402,
      "Experimental": 6402,
      "LedgerTransition": 6402,
      "Query": 6402,
      "ReplayControl": 6402,
      "SessionMechanics": 6402,
      "Subscription": 6402
    },
    "name": "InvalidProgramPath"
  },
  {
    "codes": {
      "Declaration": 6403,
      "EventInjection": 6403,
      "Experimental": 6403,
      "LedgerTransition": 6403,
      "Query": 6403,
      "ReplayControl": 6403,
      "SessionMechanics": 6403,
      "Subscription": 6403
    },
    "name": "ProgramNotExecutable"
  },
  {
    "codes": {
      "Declaration": 6404,
      "EventInjection": 6404,
      "Experimental": 6404,
      "LedgerTransition": 6404,
      "Query": 6404,
      "ReplayControl": 6404,
      "SessionMechanics": 6404,
      "Subscription": 6404
    },
    "name": "InvalidAccountId"
  },
  {
    "codes": {
      "Declaration": 6405,
      "EventInjection": 6405,
      "Experimental": 6405,
      "LedgerTransition": 6405,
      "Query": 6405,
      "ReplayControl": 6405,
      "SessionMechanics": 6405,
      "Subscription": 6405
    },
    "name": "InvalidAccountHome"
  },
  {
    "codes": {
      "Declaration": 6406,
      "EventInjection": 6406,
      "Experimental": 6406,
      "LedgerTransition": 6406,
      "Query": 6406,
      "ReplayControl": 6406,
      "SessionMechanics": 6406,
      "Subscription": 6406
    },
    "name": "DuplicateAccount"
  },
  {
    "codes": {
      "Declaration": 6407,
      "EventInjection": 6407,
      "Experimental": 6407,
      "LedgerTransition": 6407,
      "Query": 6407,
      "ReplayControl": 6407,
      "SessionMechanics": 6407,
      "Subscription": 6407
    },
    "name": "AccountHomeUnavailable"
  },
  {
    "codes": {
      "Declaration": 6408,
      "EventInjection": 6408,
      "Experimental": 6408,
      "LedgerTransition": 6408,
      "Query": 6408,
      "ReplayControl": 6408,
      "SessionMechanics": 6408,
      "Subscription": 6408
    },
    "name": "AccountSessionPathConflict"
  },
  {
    "codes": {
      "Declaration": 6409,
      "EventInjection": 6409,
      "Experimental": 6409,
      "LedgerTransition": 6409,
      "Query": 6409,
      "ReplayControl": 6409,
      "SessionMechanics": 6409,
      "Subscription": 6409
    },
    "name": "AccountPoolUnsupported"
  },
  {
    "codes": {
      "Declaration": 6410,
      "EventInjection": 6410,
      "Experimental": 6410,
      "LedgerTransition": 6410,
      "Query": 6410,
      "ReplayControl": 6410,
      "SessionMechanics": 6410,
      "Subscription": 6410
    },
    "name": "AccountHomeSettingMissing"
  },
  {
    "codes": {
      "Declaration": 6411,
      "EventInjection": 6411,
      "Experimental": 6411,
      "LedgerTransition": 6411,
      "Query": 6411,
      "ReplayControl": 6411,
      "SessionMechanics": 6411,
      "Subscription": 6411
    },
    "name": "EmptyAccountPool"
  },
  {
    "codes": {
      "Declaration": 6412,
      "EventInjection": 6412,
      "Experimental": 6412,
      "LedgerTransition": 6412,
      "Query": 6412,
      "ReplayControl": 6412,
      "SessionMechanics": 6412,
      "Subscription": 6412
    },
    "name": "TerminalDeclarationRefused"
  },
  {
    "codes": {
      "Declaration": 6413,
      "EventInjection": 6413,
      "Experimental": 6413,
      "LedgerTransition": 6413,
      "Query": 6413,
      "ReplayControl": 6413,
      "SessionMechanics": 6413,
      "Subscription": 6413
    },
    "name": "HarnessPathReadFailed"
  },
  {
    "codes": {
      "Declaration": 6414,
      "EventInjection": 6414,
      "Experimental": 6414,
      "LedgerTransition": 6414,
      "Query": 6414,
      "ReplayControl": 6414,
      "SessionMechanics": 6414,
      "Subscription": 6414
    },
    "name": "HarnessVersionUnsupported"
  },
  {
    "codes": {
      "Lifecycle": 4
    },
    "name": "AlreadyRunning"
  },
  {
    "codes": {
      "Lifecycle": 7
    },
    "name": "RuntimeOpenFailed"
  },
  {
    "codes": {
      "Lifecycle": 8
    },
    "name": "LifecyclePersistenceFailed"
  },
  {
    "codes": {
      "Lifecycle": 9
    },
    "name": "DesiredRunningUnavailable"
  },
  {
    "codes": {
      "Declaration": 38,
      "EventInjection": 38,
      "Experimental": 38,
      "LedgerTransition": 38,
      "Lifecycle": 16,
      "Query": 38,
      "ReplayControl": 38,
      "SessionMechanics": 38,
      "Subscription": 38
    },
    "name": "PipelineUnavailable"
  },
  {
    "codes": {
      "Declaration": 39,
      "EventInjection": 39,
      "Experimental": 39,
      "LedgerTransition": 39,
      "Query": 39,
      "ReplayControl": 39,
      "SessionMechanics": 39,
      "Subscription": 39
    },
    "name": "PipelineNotCreated"
  },
  {
    "codes": {
      "Declaration": 40,
      "EventInjection": 40,
      "Experimental": 40,
      "LedgerTransition": 40,
      "Query": 40,
      "ReplayControl": 40,
      "SessionMechanics": 40,
      "Subscription": 40
    },
    "name": "CreationOutcomeUnknown"
  },
  {
    "codes": {
      "Declaration": 41,
      "EventInjection": 41,
      "Experimental": 41,
      "LedgerTransition": 41,
      "Query": 41,
      "ReplayControl": 41,
      "SessionMechanics": 41,
      "Subscription": 41
    },
    "name": "QueryUnanswered"
  },
  {
    "codes": {
      "Declaration": 42,
      "EventInjection": 42,
      "Experimental": 42,
      "LedgerTransition": 42,
      "Query": 42,
      "ReplayControl": 42,
      "SessionMechanics": 42,
      "Subscription": 42
    },
    "name": "ForeignPipeline"
  },
  {
    "codes": {
      "Declaration": 43,
      "EventInjection": 43,
      "Experimental": 43,
      "LedgerTransition": 43,
      "Query": 43,
      "ReplayControl": 43,
      "SessionMechanics": 43,
      "Subscription": 43
    },
    "name": "IdempotencyConflict"
  },
  {
    "codes": {
      "Declaration": 44,
      "EventInjection": 44,
      "Experimental": 44,
      "LedgerTransition": 44,
      "Query": 44,
      "ReplayControl": 44,
      "SessionMechanics": 44,
      "Subscription": 44
    },
    "name": "CommitFrameTooLarge"
  },
  {
    "codes": {
      "Declaration": 46,
      "EventInjection": 46,
      "Experimental": 46,
      "LedgerTransition": 46,
      "Query": 46,
      "ReplayControl": 46,
      "SessionMechanics": 46,
      "Subscription": 46
    },
    "name": "ApprovalDenied"
  },
  {
    "codes": {
      "Declaration": 47,
      "EventInjection": 47,
      "Experimental": 47,
      "LedgerTransition": 47,
      "Query": 47,
      "ReplayControl": 47,
      "SessionMechanics": 47,
      "Subscription": 47
    },
    "name": "UnknownQuestion"
  },
  {
    "codes": {
      "Declaration": 48,
      "EventInjection": 48,
      "Experimental": 48,
      "LedgerTransition": 48,
      "Lifecycle": 17,
      "Query": 48,
      "ReplayControl": 48,
      "SessionMechanics": 48,
      "Subscription": 48
    },
    "name": "TargetMismatch"
  },
  {
    "codes": {
      "Declaration": 49,
      "EventInjection": 49,
      "Experimental": 49,
      "LedgerTransition": 49,
      "Query": 49,
      "ReplayControl": 49,
      "SessionMechanics": 49,
      "Subscription": 49
    },
    "name": "IncompatibleConnection"
  }
];
export const BoundaryActivationRejection = [
  "boundary_disagrees_with_derivation",
  "stale_boundary_generation",
  "boundary_leaf_unresolved",
  "request_not_injectable",
  "duplicate_primary_output"
];
export const MoveToScopeRejection = [
  "empty_move_set",
  "source_unresolved",
  "target_scope_unresolved",
  "target_scope_is_template",
  "local_collision_in_target",
  "boundary_synthesis_refused",
  "boundary_actor_immovable",
  "would_nest_into_self",
  "reserved_local_spelling"
];
export const Relation = [
  {
    "name": "Before",
    "tag": 1
  },
  {
    "name": "After",
    "tag": 2
  }
];
export const Axis = [
  {
    "name": "Horizontal",
    "tag": 1
  },
  {
    "name": "Vertical",
    "tag": 2
  }
];
export const AnnotationKind = [
  {
    "name": "Note",
    "tag": 1
  },
  {
    "name": "Backdrop",
    "tag": 2
  }
];
export const GraphPresentationRole = [
  {
    "argument": null,
    "name": "Instrument",
    "tag": 1
  },
  {
    "argument": null,
    "name": "InlineOperation",
    "tag": 2
  },
  {
    "argument": "source",
    "name": "SystemBoundary",
    "tag": 3
  },
  {
    "argument": "sink",
    "name": "SystemBoundary",
    "tag": 3
  },
  {
    "argument": "one",
    "name": "Container",
    "tag": 4
  },
  {
    "argument": "keyed_many",
    "name": "Container",
    "tag": 4
  }
];
export const Required = [
  {
    "name": "Mandatory",
    "tag": 1
  },
  {
    "name": "Optional",
    "tag": 2
  },
  {
    "name": "Omittable",
    "tag": 3
  }
];
export const CreateInputRelation = [
  {
    "name": "UniqueObjectValues",
    "tag": 1
  },
  {
    "name": "ForbiddenWhenPresent",
    "tag": 3
  },
  {
    "name": "StartsWhen",
    "tag": 4
  },
  {
    "name": "RequiresValue",
    "tag": 5
  }
];
export const ConfigConstraint = [
  {
    "name": "Interval",
    "tag": 1
  },
  {
    "name": "IntegerCount",
    "tag": 2
  },
  {
    "name": "FiniteNumber",
    "tag": 3
  },
  {
    "name": "ClosedUnitInterval",
    "tag": 4
  },
  {
    "name": "ClosedTags",
    "tag": 5
  },
  {
    "name": "CanonicalText",
    "tag": 6
  },
  {
    "name": "CanonicalTypeExpr",
    "tag": 7
  },
  {
    "name": "ExactPayloadPath",
    "tag": 8
  },
  {
    "name": "CanonicalBaseStream",
    "tag": 9
  },
  {
    "name": "IntervalList",
    "tag": 10
  },
  {
    "name": "TextWithSuggestions",
    "tag": 11
  }
];
export const CreateInputState = [
  {
    "name": "NotRequired",
    "tag": 1
  },
  {
    "name": "Authoring",
    "tag": 2
  }
];
export const CreateAdmission = [
  {
    "name": "Accepted",
    "tag": 1
  },
  {
    "name": "Missing",
    "tag": 2
  }
];
export const IntervalDomain = [
  "milliseconds",
  "nonzero_milliseconds"
];
export const TextDomain = [
  "label",
  "name",
  "tool_name",
  "model_provider_name",
  "model_name"
];
export const APPROVAL_VALUES = [
  "none",
  "required"
];
export const LifecycleWord = [
  {
    "as_str": "standing",
    "pipeline_stands": true
  },
  {
    "as_str": "activation_failed",
    "pipeline_stands": false
  },
  {
    "as_str": "revision_adoption_failed",
    "pipeline_stands": true
  },
  {
    "as_str": "recovery_failed",
    "pipeline_stands": false
  }
];
export const BuiltinObservationName = [
  {
    "as_str": "DeliveryOccurrence",
    "name": "DeliveryOccurrence",
    "tag": 0
  },
  {
    "as_str": "DeliveryException",
    "name": "DeliveryException",
    "tag": 1
  },
  {
    "as_str": "ProcessingDisposition",
    "name": "ProcessingDisposition",
    "tag": 2
  },
  {
    "as_str": "AdmissionDelay",
    "name": "AdmissionDelay",
    "tag": 3
  },
  {
    "as_str": "DeadLetterEntry",
    "name": "DeadLetterEntry",
    "tag": 4
  },
  {
    "as_str": "EffectItem",
    "name": "EffectItem",
    "tag": 5
  },
  {
    "as_str": "EffectFailed",
    "name": "EffectFailed",
    "tag": 6
  },
  {
    "as_str": "IncarnationTransition",
    "name": "IncarnationTransition",
    "tag": 7
  },
  {
    "as_str": "ActivationOutcome",
    "name": "ActivationOutcome",
    "tag": 8
  },
  {
    "as_str": "ApprovalSettlement",
    "name": "ApprovalSettlement",
    "tag": 9
  },
  {
    "as_str": "OperationTransition",
    "name": "OperationTransition",
    "tag": 10
  },
  {
    "as_str": "CausalChain",
    "name": "CausalChain",
    "tag": 11
  },
  {
    "as_str": "BoundaryDelayExceeded",
    "name": "BoundaryDelayExceeded",
    "tag": 12
  },
  {
    "as_str": "EditAttribution",
    "name": "EditAttribution",
    "tag": 14
  },
  {
    "as_str": "RoutingDecision",
    "name": "RoutingDecision",
    "tag": 15
  },
  {
    "as_str": "CustodyClaim",
    "name": "CustodyClaim",
    "tag": 16
  },
  {
    "as_str": "SessionTransition",
    "name": "SessionTransition",
    "tag": 17
  },
  {
    "as_str": "SubscriptionTransition",
    "name": "SubscriptionTransition",
    "tag": 18
  },
  {
    "as_str": "StoreAppend",
    "name": "StoreAppend",
    "tag": 19
  },
  {
    "as_str": "RegistrationLoaded",
    "name": "RegistrationLoaded",
    "tag": 20
  },
  {
    "as_str": "DiagnosticOccurrence",
    "name": "DiagnosticOccurrence",
    "tag": 21
  },
  {
    "as_str": "actor",
    "name": "Actor",
    "tag": 22
  },
  {
    "as_str": "incarnation",
    "name": "Incarnation",
    "tag": 23
  },
  {
    "as_str": "scope",
    "name": "Scope",
    "tag": 24
  },
  {
    "as_str": "operation",
    "name": "Operation",
    "tag": 25
  },
  {
    "as_str": "replay_session",
    "name": "ReplaySession",
    "tag": 26
  },
  {
    "as_str": "tally",
    "name": "Tally",
    "tag": 27
  },
  {
    "as_str": "plane",
    "name": "Plane",
    "tag": 28
  },
  {
    "as_str": "progress",
    "name": "Progress",
    "tag": 29
  },
  {
    "as_str": "density",
    "name": "Density",
    "tag": 30
  },
  {
    "as_str": "floor",
    "name": "Floor",
    "tag": 31
  },
  {
    "as_str": "edge",
    "name": "Edge",
    "tag": 32
  },
  {
    "as_str": "binding",
    "name": "Binding",
    "tag": 33
  },
  {
    "as_str": "storage",
    "name": "Storage",
    "tag": 34
  },
  {
    "as_str": "boundary_growth",
    "name": "BoundaryGrowth",
    "tag": 35
  },
  {
    "as_str": "instance_transition",
    "name": "InstanceTransition",
    "tag": 36
  },
  {
    "as_str": "restart",
    "name": "Restart",
    "tag": 38
  },
  {
    "as_str": "daemon_shutdown",
    "name": "DaemonShutdown",
    "tag": 39
  },
  {
    "as_str": "stream_start",
    "name": "StreamStart",
    "tag": 40
  },
  {
    "as_str": "system_activation_outcome",
    "name": "SystemActivationOutcome",
    "tag": 41
  },
  {
    "as_str": "system_revision_adoption_outcome",
    "name": "SystemRevisionAdoptionOutcome",
    "tag": 42
  },
  {
    "as_str": "system_recovery_outcome",
    "name": "SystemRecoveryOutcome",
    "tag": 43
  },
  {
    "as_str": "system_pause_accepted",
    "name": "SystemPauseAccepted",
    "tag": 44
  },
  {
    "as_str": "system_resume_accepted",
    "name": "SystemResumeAccepted",
    "tag": 45
  },
  {
    "as_str": "system_record_rejected",
    "name": "SystemRecordRejected",
    "tag": 46
  },
  {
    "as_str": "edit_accepted",
    "name": "EditAccepted",
    "tag": 47
  },
  {
    "as_str": "edit_rejected",
    "name": "EditRejected",
    "tag": 48
  }
];
export const SystemFactKind = [
  {
    "as_str": "Manifest",
    "name": "Manifest",
    "tag": 1
  },
  {
    "as_str": "StreamStart",
    "name": "StreamStart",
    "tag": 3
  },
  {
    "as_str": "Restart",
    "name": "Restart",
    "tag": 4
  },
  {
    "as_str": "Health",
    "name": "Health",
    "tag": 5
  },
  {
    "as_str": "ActivationOutcome",
    "name": "ActivationOutcome",
    "tag": 6
  },
  {
    "as_str": "RevisionAdoptionOutcome",
    "name": "RevisionAdoptionOutcome",
    "tag": 7
  },
  {
    "as_str": "RecoveryOutcome",
    "name": "RecoveryOutcome",
    "tag": 8
  },
  {
    "as_str": "PauseAccepted",
    "name": "PauseAccepted",
    "tag": 9
  },
  {
    "as_str": "ResumeAccepted",
    "name": "ResumeAccepted",
    "tag": 10
  },
  {
    "as_str": "DaemonShutdown",
    "name": "DaemonShutdown",
    "tag": 11
  },
  {
    "as_str": "DeadLetterEntry",
    "name": "DeadLetterEntry",
    "tag": 12
  },
  {
    "as_str": "RecordRejected",
    "name": "RecordRejected",
    "tag": 13
  }
];
export const ActorHealthState = [
  "running",
  "waiting",
  "backpressure",
  "failed",
  "stopped"
];
export const ActorHealthReasonCode = [
  {
    "as_str": "poisoned",
    "waits": false
  },
  {
    "as_str": "source_failure",
    "waits": false
  },
  {
    "as_str": "capacity",
    "waits": false
  },
  {
    "as_str": "activation_failed",
    "waits": false
  },
  {
    "as_str": "recovery_refused",
    "waits": false
  },
  {
    "as_str": "kernel_fault",
    "waits": false
  },
  {
    "as_str": "harness_unbound",
    "waits": true
  },
  {
    "as_str": "harness_unusable",
    "waits": true
  },
  {
    "as_str": "config_unresolved",
    "waits": true
  },
  {
    "as_str": "hook_channel_pending",
    "waits": true
  },
  {
    "as_str": "quota_exhausted",
    "waits": true
  },
  {
    "as_str": "authentication_required",
    "waits": true
  },
  {
    "as_str": "terminal_unbound",
    "waits": true
  },
  {
    "as_str": "terminal_unusable",
    "waits": true
  },
  {
    "as_str": "session_refused",
    "waits": true
  },
  {
    "as_str": "session_ended",
    "waits": true
  },
  {
    "as_str": "edit_pending",
    "waits": true
  },
  {
    "as_str": "input_line_dirty",
    "waits": true
  },
  {
    "as_str": "question_pending",
    "waits": true
  },
  {
    "as_str": "endpoint_unbound",
    "waits": true
  },
  {
    "as_str": "harness_version_unsupported",
    "waits": true
  }
];
export const ApprovalSummaryUnavailable = [
  {
    "name": "ProductEffectSummaryIsUnit",
    "tag": 1
  },
  {
    "name": "EffectProjectionFailed",
    "tag": 2
  },
  {
    "name": "RangeFromConfigReference",
    "tag": 3
  }
];
export const ApprovalEffectKind = [
  {
    "name": "Http",
    "tag": 1
  },
  {
    "name": "FileRead",
    "tag": 2
  },
  {
    "name": "FileWrite",
    "tag": 3
  },
  {
    "name": "Spawn",
    "tag": 4
  },
  {
    "name": "Notify",
    "tag": 5
  },
  {
    "name": "AgentInvoke",
    "tag": 6
  },
  {
    "name": "HarnessSend",
    "tag": 7
  },
  {
    "name": "Edit",
    "tag": 8
  }
];
export const ApprovalDecisionKind = [
  "approved",
  "denied"
];
export const PreprocessKind = [
  "map",
  "filter",
  "bang",
  "parse",
  "flatten",
  "encode"
];
export const DeadLetterReasonKind = [
  "processing",
  "outcome_unclaimed",
  "destination_gone",
  "poisoned",
  "actor_declared",
  "capacity",
  "sender_retired"
];
export const LifecyclePhase = [
  {
    "name": "Draining",
    "tag": 1
  },
  {
    "name": "AdmissionClosed",
    "tag": 2
  },
  {
    "name": "Terminated",
    "tag": 3
  },
  {
    "name": "Prepared",
    "tag": 4
  },
  {
    "name": "Activated",
    "tag": 5
  },
  {
    "name": "Restarted",
    "tag": 6
  },
  {
    "name": "ConfigRestarted",
    "tag": 7
  },
  {
    "name": "Abandoned",
    "tag": 8
  },
  {
    "name": "ResumeDenied",
    "tag": 9
  },
  {
    "name": "ConfigApplied",
    "tag": 10
  }
];
export const PauseMode = [
  {
    "name": "Pause",
    "tag": 1
  },
  {
    "name": "ForcePause",
    "tag": 2
  }
];
export const LifecycleAccepted = [
  {
    "name": "Resumed",
    "tag": 1
  },
  {
    "name": "Paused",
    "tag": 2
  }
];
export const SubscriptionFrame = [
  {
    "name": "Lossless",
    "tag": 1
  },
  {
    "name": "Conflated",
    "tag": 2
  },
  {
    "name": "Credit",
    "tag": 3
  },
  {
    "name": "RetentionComplete",
    "tag": 4
  },
  {
    "name": "Signal",
    "tag": 5
  }
];
export const FrameOrigin = [
  {
    "name": "Retained",
    "tag": 1
  },
  {
    "name": "Live",
    "tag": 2
  }
];
export const SubscriptionEndReason = [
  {
    "name": "ByClient",
    "tag": 1
  },
  {
    "name": "ConsumerBehind",
    "tag": 2
  },
  {
    "name": "TargetGone",
    "tag": 3
  },
  {
    "name": "Withdrawn",
    "tag": 4
  },
  {
    "name": "SessionClosed",
    "tag": 5
  },
  {
    "name": "ResetRequired",
    "tag": 6
  },
  {
    "name": "ScopeGone",
    "tag": 7
  },
  {
    "name": "IncompatibleClient",
    "tag": 8
  },
  {
    "name": "Complete",
    "tag": 9
  }
];
export const ProductCapabilityCondition = [
  {
    "name": "Always",
    "tag": 1
  },
  {
    "name": "ConfigPresent",
    "tag": 2
  },
  {
    "name": "ConfigEquals",
    "tag": 3
  },
  {
    "name": "ConfigAbsent",
    "tag": 4
  }
];
export const ProductCapabilityAuthority = [
  {
    "name": "ProductExecutionProfile",
    "tag": 1
  }
];
export const ProductCapabilityDecision = [
  {
    "name": "Allowed",
    "tag": 1
  },
  {
    "name": "Denied",
    "tag": 2
  }
];
export const ProductCapabilitySubject = [
  {
    "name": "AgentHarness",
    "tag": 1
  }
];
export const Exit = [
  {
    "name": "None",
    "tag": 0
  },
  {
    "name": "Failed",
    "tag": 1
  },
  {
    "name": "FixRequest",
    "tag": 2
  },
  {
    "name": "ChooseLocation",
    "tag": 3
  },
  {
    "name": "Wait",
    "tag": 4
  }
];
export const Ceilings = {
  "Identity": {
    "max_bytes": 1048576,
    "max_container_entries": 65535,
    "max_depth": 64,
    "max_string_bytes": 1048576
  },
  "Wire": {
    "max_bytes": 1048576,
    "max_container_entries": 65535,
    "max_depth": 64,
    "max_string_bytes": 1048576
  }
};
export const DEFAULT_WIRE_CAPACITY = 64;
export const MAX_SEGMENT_BODY_BYTES = 65536;
export const PORT_SHAPE_MAX_DEPTH = 16;
export const PORT_OBJECT_MAX_FIELDS = 64;
export const OWNER_LOCAL_SOCKET_NAME = "daemon.sock";
export const MAX_LIVE_CORRELATIONS = 4096;
export const TIMELINE_MAX_BINS = 4096;
export const MAX_REASSEMBLED_BODY_BYTES = 16777216;
export const QueryId = {
  "ActorCatalog": {
    "name": "actor.catalog",
    "paging": "None"
  },
  "ActorConfigurationAdmission": {
    "name": "actor.configure-admission",
    "paging": "None"
  },
  "ActorCreateAdmission": {
    "name": "actor.create-admission",
    "paging": "None"
  },
  "ActorCreateInputs": {
    "name": "actor.create-inputs",
    "paging": "None"
  },
  "ActorEvents": {
    "name": "actor.events",
    "paging": "OptionalImmutableCursor"
  },
  "ActorLatestEmissions": {
    "name": "actor.latest-emissions",
    "paging": "OptionalImmutableCursor"
  },
  "ActorLatestReceived": {
    "name": "actor.latest-received",
    "paging": "None"
  },
  "AgentHarnessCandidates": {
    "name": "agent.harness-candidates",
    "paging": "None"
  },
  "AgentHarnesses": {
    "name": "agent.harnesses",
    "paging": "None"
  },
  "AgentTerminals": {
    "name": "agent.terminals",
    "paging": "None"
  },
  "ArrivalPreprocess": {
    "name": "arrival.preprocess",
    "paging": "None"
  },
  "ArrivalScan": {
    "name": "arrival.scan",
    "paging": "OptionalImmutableCursor"
  },
  "AuthoringActorAccess": {
    "name": "authoring.actor-access",
    "paging": "None"
  },
  "AuthoringActorPorts": {
    "name": "authoring.actor-ports",
    "paging": "None"
  },
  "AuthoringEditAdmission": {
    "name": "authoring.edit-admission",
    "paging": "None"
  },
  "AuthoringSnapshot": {
    "name": "authoring-snapshot",
    "paging": "OptionalRetainedCursor"
  },
  "Catalog": {
    "name": "query.catalog",
    "paging": "None"
  },
  "DaemonHarnesses": {
    "name": "daemon.harnesses",
    "paging": "None"
  },
  "DaemonHealth": {
    "name": "daemon.health",
    "paging": "None"
  },
  "DeadLetters": {
    "name": "dead.letters",
    "paging": "OptionalImmutableCursor"
  },
  "ObservationScan": {
    "name": "observation-scan",
    "paging": "OptionalImmutableCursor"
  },
  "PipelineHealth": {
    "name": "pipeline.health",
    "paging": "None"
  },
  "PipelineRoots": {
    "name": "pipeline.roots",
    "paging": "None"
  },
  "Pipelines": {
    "name": "pipelines",
    "paging": "None"
  },
  "Presentation": {
    "name": "structure.presentation",
    "paging": "None"
  },
  "Records": {
    "name": "records",
    "paging": "OptionalImmutableCursor"
  },
  "Rollup": {
    "name": "display.rollup",
    "paging": "None"
  },
  "RuntimeApprovals": {
    "name": "runtime.approvals",
    "paging": "OptionalImmutableCursor"
  },
  "TimelineAt": {
    "name": "timeline.at",
    "paging": "None"
  },
  "TimelineBins": {
    "name": "timeline.bins",
    "paging": "None"
  },
  "Transitions": {
    "name": "instance.transitions",
    "paging": "OptionalImmutableCursor"
  }
};
export const SubscriptionTarget = {
  "ActorEvents": {
    "delivery": "Credit",
    "name": "actor.events"
  },
  "AuthoringCommits": {
    "delivery": "Credit",
    "name": "authoring-commits"
  },
  "DisplayFrames": {
    "delivery": "Credit",
    "name": "display.frames"
  },
  "EdgeDepths": {
    "delivery": "Credit",
    "name": "edge.depths"
  },
  "PipelineRoots": {
    "delivery": "Credit",
    "name": "pipeline.roots"
  },
  "Records": {
    "delivery": "Credit",
    "name": "records"
  },
  "SessionSignal": {
    "delivery": "Credit",
    "name": "agent.signal"
  }
};
export const TimelineMarkKind = [
  "edit",
  "restart",
  "pause",
  "resume"
];
export const BaseShape = [
  "null",
  "bool",
  "int",
  "float",
  "string",
  "bytes",
  "uint"
];
export const EvalMode = [
  "transform",
  "predicate",
  "number",
  "reduce"
];
