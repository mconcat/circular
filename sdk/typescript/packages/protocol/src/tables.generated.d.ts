/*! Generated from the Rust declarations by crates/engine/src/closed_tables.rs. Do not edit.
 * Regenerate: cargo run --locked -p engine --example closed_tables */
export declare const ActorType: readonly [
  {
    readonly "name": "route";
    readonly "tag": 0;
  },
  {
    readonly "name": "fixture_input";
    readonly "tag": 1;
  },
  {
    readonly "name": "fixture_map";
    readonly "tag": 2;
  },
  {
    readonly "name": "fixture_filter";
    readonly "tag": 3;
  },
  {
    readonly "name": "fixture_tap";
    readonly "tag": 4;
  },
  {
    readonly "name": "fixture_project_output";
    readonly "tag": 5;
  },
  {
    readonly "name": "editable_counter";
    readonly "tag": 6;
  },
  {
    readonly "name": "editable_aux";
    readonly "tag": 7;
  },
  {
    readonly "name": "editable_scope_probe";
    readonly "tag": 8;
  },
  {
    readonly "name": "pipeline_actor";
    readonly "tag": 9;
  },
  {
    readonly "name": "debounce";
    readonly "tag": 10;
  },
  {
    readonly "name": "alert";
    readonly "tag": 12;
  },
  {
    readonly "name": "tap";
    readonly "tag": 25;
  },
  {
    readonly "name": "input";
    readonly "tag": 26;
  },
  {
    readonly "name": "output";
    readonly "tag": 27;
  },
  {
    readonly "name": "replicator";
    readonly "tag": 28;
  },
  {
    readonly "name": "agent";
    readonly "tag": 29;
  },
  {
    readonly "name": "timer";
    readonly "tag": 39;
  },
  {
    readonly "name": "tool_executor";
    readonly "tag": 42;
  },
  {
    readonly "name": "notify";
    readonly "tag": 45;
  },
  {
    readonly "name": "fixture_panic";
    readonly "tag": 56;
  },
  {
    readonly "name": "request";
    readonly "tag": 57;
  },
  {
    readonly "name": "file";
    readonly "tag": 58;
  },
  {
    readonly "name": "otlp";
    readonly "tag": 60;
  },
  {
    readonly "name": "match";
    readonly "tag": 61;
  },
  {
    readonly "name": "form";
    readonly "tag": 64;
  },
  {
    readonly "name": "webhook";
    readonly "tag": 66;
  },
  {
    readonly "name": "text";
    readonly "tag": 67;
  },
];
export declare const Partition: readonly [
  {
    readonly "name": "SessionMechanics";
    readonly "tag": 1;
  },
  {
    readonly "name": "Declaration";
    readonly "tag": 2;
  },
  {
    readonly "name": "Query";
    readonly "tag": 3;
  },
  {
    readonly "name": "Subscription";
    readonly "tag": 4;
  },
  {
    readonly "name": "EventInjection";
    readonly "tag": 5;
  },
  {
    readonly "name": "LedgerTransition";
    readonly "tag": 6;
  },
  {
    readonly "name": "ReplayControl";
    readonly "tag": 8;
  },
  {
    readonly "name": "Experimental";
    readonly "tag": 9;
  },
  {
    readonly "name": "Lifecycle";
    readonly "tag": 11;
  },
];
export declare const RESERVED_CAPABILITY_PARTITION_TAG: 10;
export declare const StableVerb: readonly [
  {
    readonly "body": "Value";
    readonly "name": "Hello";
    readonly "partition": "SessionMechanics";
    readonly "tag": 1;
  },
  {
    readonly "body": "Value";
    readonly "name": "HelloAck";
    readonly "partition": "SessionMechanics";
    readonly "tag": 2;
  },
  {
    readonly "body": "Absent";
    readonly "name": "Goodbye";
    readonly "partition": "SessionMechanics";
    readonly "tag": 3;
  },
  {
    readonly "body": "Value";
    readonly "name": "Edit";
    readonly "partition": "Declaration";
    readonly "tag": 87;
  },
  {
    readonly "body": "Value";
    readonly "name": "UpsertActor";
    readonly "partition": "Declaration";
    readonly "tag": 8;
  },
  {
    readonly "body": "Value";
    readonly "name": "RetireActor";
    readonly "partition": "Declaration";
    readonly "tag": 9;
  },
  {
    readonly "body": "Value";
    readonly "name": "UpsertEdge";
    readonly "partition": "Declaration";
    readonly "tag": 10;
  },
  {
    readonly "body": "Value";
    readonly "name": "RetireEdge";
    readonly "partition": "Declaration";
    readonly "tag": 11;
  },
  {
    readonly "body": "Value";
    readonly "name": "UpsertScope";
    readonly "partition": "Declaration";
    readonly "tag": 12;
  },
  {
    readonly "body": "Value";
    readonly "name": "RetireScope";
    readonly "partition": "Declaration";
    readonly "tag": 13;
  },
  {
    readonly "body": "Value";
    readonly "name": "MoveToScope";
    readonly "partition": "Declaration";
    readonly "tag": 80;
  },
  {
    readonly "body": "Value";
    readonly "name": "UpsertExportMount";
    readonly "partition": "Declaration";
    readonly "tag": 14;
  },
  {
    readonly "body": "Value";
    readonly "name": "RetireExportMount";
    readonly "partition": "Declaration";
    readonly "tag": 15;
  },
  {
    readonly "body": "Value";
    readonly "name": "UpsertAnnotation";
    readonly "partition": "Declaration";
    readonly "tag": 16;
  },
  {
    readonly "body": "Value";
    readonly "name": "RetireAnnotation";
    readonly "partition": "Declaration";
    readonly "tag": 17;
  },
  {
    readonly "body": "Value";
    readonly "name": "SetPresentation";
    readonly "partition": "Declaration";
    readonly "tag": 18;
  },
  {
    readonly "body": "Value";
    readonly "name": "SetFlags";
    readonly "partition": "Declaration";
    readonly "tag": 19;
  },
  {
    readonly "body": "Value";
    readonly "name": "UpsertTemplate";
    readonly "partition": "Declaration";
    readonly "tag": 83;
  },
  {
    readonly "body": "Value";
    readonly "name": "RetireTemplate";
    readonly "partition": "Declaration";
    readonly "tag": 84;
  },
  {
    readonly "body": "Value";
    readonly "name": "CommandResult";
    readonly "partition": "Declaration";
    readonly "tag": 21;
  },
  {
    readonly "body": "Value";
    readonly "name": "Query";
    readonly "partition": "Query";
    readonly "tag": 22;
  },
  {
    readonly "body": "Value";
    readonly "name": "QueryResult";
    readonly "partition": "Query";
    readonly "tag": 23;
  },
  {
    readonly "body": "Absent";
    readonly "name": "QueryClose";
    readonly "partition": "Query";
    readonly "tag": 85;
  },
  {
    readonly "body": "Value";
    readonly "name": "Subscribe";
    readonly "partition": "Subscription";
    readonly "tag": 24;
  },
  {
    readonly "body": "Value";
    readonly "name": "SubscribeAck";
    readonly "partition": "Subscription";
    readonly "tag": 25;
  },
  {
    readonly "body": "Value";
    readonly "name": "Credit";
    readonly "partition": "Subscription";
    readonly "tag": 26;
  },
  {
    readonly "body": "Absent";
    readonly "name": "Unsubscribe";
    readonly "partition": "Subscription";
    readonly "tag": 27;
  },
  {
    readonly "body": "Value";
    readonly "name": "Frame";
    readonly "partition": "Subscription";
    readonly "tag": 28;
  },
  {
    readonly "body": "Value";
    readonly "name": "SubscriptionEnded";
    readonly "partition": "Subscription";
    readonly "tag": 29;
  },
  {
    readonly "body": "Value";
    readonly "name": "Inject";
    readonly "partition": "EventInjection";
    readonly "tag": 30;
  },
  {
    readonly "body": "Value";
    readonly "name": "InjectAck";
    readonly "partition": "EventInjection";
    readonly "tag": 31;
  },
  {
    readonly "body": "Value";
    readonly "name": "TypeKeys";
    readonly "partition": "EventInjection";
    readonly "tag": 92;
  },
  {
    readonly "body": "Value";
    readonly "name": "TypeKeysAck";
    readonly "partition": "EventInjection";
    readonly "tag": 93;
  },
  {
    readonly "body": "Value";
    readonly "name": "ResizeTerminal";
    readonly "partition": "EventInjection";
    readonly "tag": 94;
  },
  {
    readonly "body": "Value";
    readonly "name": "ResizeTerminalAck";
    readonly "partition": "EventInjection";
    readonly "tag": 95;
  },
  {
    readonly "body": "Value";
    readonly "name": "ApprovalDecide";
    readonly "partition": "LedgerTransition";
    readonly "tag": 32;
  },
  {
    readonly "body": "Value";
    readonly "name": "SetObservationControl";
    readonly "partition": "LedgerTransition";
    readonly "tag": 33;
  },
  {
    readonly "body": "Value";
    readonly "name": "TransitionResult";
    readonly "partition": "LedgerTransition";
    readonly "tag": 34;
  },
  {
    readonly "body": "Value";
    readonly "name": "SetAgentHarness";
    readonly "partition": "LedgerTransition";
    readonly "tag": 86;
  },
  {
    readonly "body": "Value";
    readonly "name": "CreatePipeline";
    readonly "partition": "LedgerTransition";
    readonly "tag": 88;
  },
  {
    readonly "body": "Value";
    readonly "name": "RenamePipeline";
    readonly "partition": "LedgerTransition";
    readonly "tag": 89;
  },
  {
    readonly "body": "Value";
    readonly "name": "RetirePipeline";
    readonly "partition": "LedgerTransition";
    readonly "tag": 90;
  },
  {
    readonly "body": "Value";
    readonly "name": "SetAgentTerminal";
    readonly "partition": "LedgerTransition";
    readonly "tag": 91;
  },
  {
    readonly "body": "Value";
    readonly "name": "ReplayStart";
    readonly "partition": "ReplayControl";
    readonly "tag": 41;
  },
  {
    readonly "body": "Value";
    readonly "name": "ReplayRewind";
    readonly "partition": "ReplayControl";
    readonly "tag": 42;
  },
  {
    readonly "body": "Absent";
    readonly "name": "ReplayEnd";
    readonly "partition": "ReplayControl";
    readonly "tag": 43;
  },
  {
    readonly "body": "Value";
    readonly "name": "ReplayResult";
    readonly "partition": "ReplayControl";
    readonly "tag": 44;
  },
  {
    readonly "body": "Value";
    readonly "name": "Resume";
    readonly "partition": "Lifecycle";
    readonly "tag": 77;
  },
  {
    readonly "body": "Value";
    readonly "name": "Pause";
    readonly "partition": "Lifecycle";
    readonly "tag": 78;
  },
  {
    readonly "body": "Value";
    readonly "name": "LifecycleResult";
    readonly "partition": "Lifecycle";
    readonly "tag": 79;
  },
];
export declare const RESERVED_CAPABILITY_VERB_TAG_FIRST: 45;
export declare const RESERVED_CAPABILITY_VERB_TAG_COUNT: 32;
export declare const DeclarationCommand: readonly [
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
  "RetireTemplate",
];
export declare const ContentKind: readonly [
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
  "ReplaceAuthoringEnvironment",
];
export declare const HarnessRotation: readonly [
  "on_limit",
  "round_robin",
];
export declare const HarnessLoginStatus: readonly [
  "logged_in",
  "not_logged_in",
  "unknown",
];
export declare const HarnessLoginReason: readonly [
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
  "interrupted",
];
export declare const HarnessVersionStatus: readonly [
  "compatible",
  "unsupported",
  "unknown",
];
export declare const AccountStatus: readonly [
  "available",
  "quota_exhausted",
  "authentication_required",
  "query_failed",
  "request_limited",
];
export declare const SESSION_EVENT_FORMS: readonly [
  {
    readonly "fields": readonly [
      {
        readonly "about": "True if the terminal's input line holds input that has not been submitted or cleared.";
        readonly "name": "dirty";
        readonly "shape": "bool";
      },
    ];
    readonly "kind": "input_line";
  },
];
export declare const RejectionReason: readonly [
  {
    readonly "codes": {
      readonly "Declaration": 1;
      readonly "EventInjection": 1;
      readonly "Experimental": 1;
      readonly "LedgerTransition": 1;
      readonly "Lifecycle": 1;
      readonly "Query": 1;
      readonly "ReplayControl": 1;
      readonly "SessionMechanics": 1;
      readonly "Subscription": 1;
    };
    readonly "name": "Malformed";
  },
  {
    readonly "codes": {
      readonly "Declaration": 2;
      readonly "EventInjection": 2;
      readonly "Experimental": 2;
      readonly "LedgerTransition": 2;
      readonly "Query": 2;
      readonly "ReplayControl": 2;
      readonly "SessionMechanics": 2;
      readonly "Subscription": 2;
    };
    readonly "name": "Unresolved";
  },
  {
    readonly "codes": {
      readonly "Declaration": 3;
      readonly "EventInjection": 3;
      readonly "Experimental": 3;
      readonly "LedgerTransition": 3;
      readonly "Lifecycle": 1;
      readonly "Query": 3;
      readonly "ReplayControl": 3;
      readonly "SessionMechanics": 3;
      readonly "Subscription": 3;
    };
    readonly "name": "MalformedPayload";
  },
  {
    readonly "codes": {
      readonly "Declaration": 4;
      readonly "EventInjection": 4;
      readonly "Experimental": 4;
      readonly "LedgerTransition": 4;
      readonly "Lifecycle": 10;
      readonly "Query": 4;
      readonly "ReplayControl": 4;
      readonly "SessionMechanics": 4;
      readonly "Subscription": 4;
    };
    readonly "name": "HelloRequired";
  },
  {
    readonly "codes": {
      readonly "Declaration": 5;
      readonly "EventInjection": 5;
      readonly "Experimental": 5;
      readonly "LedgerTransition": 5;
      readonly "Lifecycle": 11;
      readonly "Query": 5;
      readonly "ReplayControl": 5;
      readonly "SessionMechanics": 5;
      readonly "Subscription": 5;
    };
    readonly "name": "SessionClosed";
  },
  {
    readonly "codes": {
      readonly "Declaration": 6;
      readonly "EventInjection": 6;
      readonly "Experimental": 6;
      readonly "LedgerTransition": 6;
      readonly "Query": 6;
      readonly "ReplayControl": 6;
      readonly "SessionMechanics": 6;
      readonly "Subscription": 6;
    };
    readonly "name": "UnexpectedHello";
  },
  {
    readonly "codes": {
      readonly "Declaration": 7;
      readonly "EventInjection": 7;
      readonly "Experimental": 7;
      readonly "LedgerTransition": 7;
      readonly "Lifecycle": 12;
      readonly "Query": 7;
      readonly "ReplayControl": 7;
      readonly "SessionMechanics": 7;
      readonly "Subscription": 7;
    };
    readonly "name": "OutboundOnly";
  },
  {
    readonly "codes": {
      readonly "Declaration": 8;
      readonly "EventInjection": 8;
      readonly "Experimental": 8;
      readonly "LedgerTransition": 8;
      readonly "Lifecycle": 13;
      readonly "Query": 8;
      readonly "ReplayControl": 8;
      readonly "SessionMechanics": 8;
      readonly "Subscription": 8;
    };
    readonly "name": "RoleInsufficient";
  },
  {
    readonly "codes": {
      readonly "Declaration": 9;
      readonly "EventInjection": 9;
      readonly "Experimental": 9;
      readonly "LedgerTransition": 9;
      readonly "Query": 9;
      readonly "ReplayControl": 9;
      readonly "SessionMechanics": 9;
      readonly "Subscription": 9;
    };
    readonly "name": "ProtocolVersionMismatch";
  },
  {
    readonly "codes": {
      readonly "Declaration": 10;
      readonly "EventInjection": 10;
      readonly "Experimental": 10;
      readonly "LedgerTransition": 10;
      readonly "Query": 10;
      readonly "ReplayControl": 10;
      readonly "SessionMechanics": 10;
      readonly "Subscription": 10;
    };
    readonly "name": "IncompleteFeatures";
  },
  {
    readonly "codes": {
      readonly "Declaration": 11;
      readonly "EventInjection": 11;
      readonly "Experimental": 11;
      readonly "LedgerTransition": 11;
      readonly "Query": 11;
      readonly "ReplayControl": 11;
      readonly "SessionMechanics": 11;
      readonly "Subscription": 11;
    };
    readonly "name": "OwnerLocalRequired";
  },
  {
    readonly "codes": {
      readonly "Declaration": 15;
      readonly "EventInjection": 15;
      readonly "Experimental": 15;
      readonly "LedgerTransition": 15;
      readonly "Query": 15;
      readonly "ReplayControl": 15;
      readonly "SessionMechanics": 15;
      readonly "Subscription": 15;
    };
    readonly "name": "EntropyUnavailable";
  },
  {
    readonly "codes": {
      readonly "Declaration": 16;
      readonly "EventInjection": 16;
      readonly "Experimental": 16;
      readonly "LedgerTransition": 16;
      readonly "Query": 16;
      readonly "ReplayControl": 16;
      readonly "SessionMechanics": 16;
      readonly "Subscription": 16;
    };
    readonly "name": "GrantedUnrequestedRole";
  },
  {
    readonly "codes": {
      readonly "Declaration": 17;
      readonly "EventInjection": 17;
      readonly "Experimental": 17;
      readonly "LedgerTransition": 17;
      readonly "Lifecycle": 14;
      readonly "Query": 17;
      readonly "ReplayControl": 17;
      readonly "SessionMechanics": 17;
      readonly "Subscription": 17;
    };
    readonly "name": "LiveCorrelationUnavailable";
  },
  {
    readonly "codes": {
      readonly "Declaration": 19;
      readonly "EventInjection": 19;
      readonly "Experimental": 19;
      readonly "LedgerTransition": 19;
      readonly "Lifecycle": 15;
      readonly "Query": 19;
      readonly "ReplayControl": 19;
      readonly "SessionMechanics": 19;
      readonly "Subscription": 19;
    };
    readonly "name": "QueryResultEncodingFailed";
  },
  {
    readonly "codes": {
      readonly "Declaration": 20;
      readonly "EventInjection": 20;
      readonly "Experimental": 20;
      readonly "LedgerTransition": 20;
      readonly "Query": 20;
      readonly "ReplayControl": 20;
      readonly "SessionMechanics": 20;
      readonly "Subscription": 20;
    };
    readonly "name": "NoStandingPipeline";
  },
  {
    readonly "codes": {
      readonly "Declaration": 21;
      readonly "EventInjection": 21;
      readonly "Experimental": 21;
      readonly "LedgerTransition": 21;
      readonly "Query": 21;
      readonly "ReplayControl": 21;
      readonly "SessionMechanics": 21;
      readonly "Subscription": 21;
    };
    readonly "name": "InputNotAccepted";
  },
  {
    readonly "codes": {
      readonly "Declaration": 22;
      readonly "EventInjection": 22;
      readonly "Experimental": 22;
      readonly "LedgerTransition": 22;
      readonly "Query": 22;
      readonly "ReplayControl": 22;
      readonly "SessionMechanics": 22;
      readonly "Subscription": 22;
    };
    readonly "name": "ActivationFailed";
  },
  {
    readonly "codes": {
      readonly "Declaration": 23;
      readonly "EventInjection": 23;
      readonly "Experimental": 23;
      readonly "LedgerTransition": 23;
      readonly "Query": 23;
      readonly "ReplayControl": 23;
      readonly "SessionMechanics": 23;
      readonly "Subscription": 23;
    };
    readonly "name": "ArrivalRecorderStopped";
  },
  {
    readonly "codes": {
      readonly "Declaration": 24;
      readonly "EventInjection": 24;
      readonly "Experimental": 24;
      readonly "LedgerTransition": 24;
      readonly "Query": 24;
      readonly "ReplayControl": 24;
      readonly "SessionMechanics": 24;
      readonly "Subscription": 24;
    };
    readonly "name": "RevisionAdoptionFailed";
  },
  {
    readonly "codes": {
      readonly "Declaration": 26;
      readonly "EventInjection": 26;
      readonly "Experimental": 26;
      readonly "LedgerTransition": 26;
      readonly "Query": 26;
      readonly "ReplayControl": 26;
      readonly "SessionMechanics": 26;
      readonly "Subscription": 26;
    };
    readonly "name": "RevisionConflict";
  },
  {
    readonly "codes": {
      readonly "Declaration": 28;
      readonly "EventInjection": 28;
      readonly "Experimental": 28;
      readonly "LedgerTransition": 28;
      readonly "Query": 28;
      readonly "ReplayControl": 28;
      readonly "SessionMechanics": 28;
      readonly "Subscription": 28;
    };
    readonly "name": "JournalFormatRejected";
  },
  {
    readonly "codes": {
      readonly "Declaration": 29;
      readonly "EventInjection": 29;
      readonly "Experimental": 29;
      readonly "LedgerTransition": 29;
      readonly "Query": 29;
      readonly "ReplayControl": 29;
      readonly "SessionMechanics": 29;
      readonly "Subscription": 29;
    };
    readonly "name": "ClosedByClient";
  },
  {
    readonly "codes": {
      readonly "Declaration": 30;
      readonly "EventInjection": 30;
      readonly "Experimental": 30;
      readonly "LedgerTransition": 30;
      readonly "Query": 30;
      readonly "ReplayControl": 30;
      readonly "SessionMechanics": 30;
      readonly "Subscription": 30;
    };
    readonly "name": "RecoveryFailed";
  },
  {
    readonly "codes": {
      readonly "Declaration": 31;
      readonly "EventInjection": 31;
      readonly "Experimental": 31;
      readonly "LedgerTransition": 31;
      readonly "Query": 31;
      readonly "ReplayControl": 31;
      readonly "SessionMechanics": 31;
      readonly "Subscription": 31;
    };
    readonly "name": "EndedBeforeAnswering";
  },
  {
    readonly "codes": {
      readonly "Declaration": 32;
      readonly "EventInjection": 32;
      readonly "Experimental": 32;
      readonly "LedgerTransition": 32;
      readonly "Query": 32;
      readonly "ReplayControl": 32;
      readonly "SessionMechanics": 32;
      readonly "Subscription": 32;
    };
    readonly "name": "BypassUnsupported";
  },
  {
    readonly "codes": {
      readonly "Declaration": 33;
      readonly "EventInjection": 33;
      readonly "Experimental": 33;
      readonly "LedgerTransition": 33;
      readonly "Query": 33;
      readonly "ReplayControl": 33;
      readonly "SessionMechanics": 33;
      readonly "Subscription": 33;
    };
    readonly "name": "SubscriptionFailed";
  },
  {
    readonly "codes": {
      readonly "Declaration": 34;
      readonly "EventInjection": 34;
      readonly "Experimental": 34;
      readonly "LedgerTransition": 34;
      readonly "Query": 34;
      readonly "ReplayControl": 34;
      readonly "SessionMechanics": 34;
      readonly "Subscription": 34;
    };
    readonly "name": "InputStopping";
  },
  {
    readonly "codes": {
      readonly "Declaration": 35;
      readonly "EventInjection": 35;
      readonly "Experimental": 35;
      readonly "LedgerTransition": 35;
      readonly "Query": 35;
      readonly "ReplayControl": 35;
      readonly "SessionMechanics": 35;
      readonly "Subscription": 35;
    };
    readonly "name": "InputRetired";
  },
  {
    readonly "codes": {
      readonly "Declaration": 36;
      readonly "EventInjection": 36;
      readonly "Experimental": 36;
      readonly "LedgerTransition": 36;
      readonly "Query": 36;
      readonly "ReplayControl": 36;
      readonly "SessionMechanics": 36;
      readonly "Subscription": 36;
    };
    readonly "name": "HarnessTransportUnsupported";
  },
  {
    readonly "codes": {
      readonly "Declaration": 37;
      readonly "EventInjection": 37;
      readonly "Experimental": 37;
      readonly "LedgerTransition": 37;
      readonly "Query": 37;
      readonly "ReplayControl": 37;
      readonly "SessionMechanics": 37;
      readonly "Subscription": 37;
    };
    readonly "name": "HarnessConfigUnsupported";
  },
  {
    readonly "codes": {
      readonly "Declaration": 6401;
      readonly "EventInjection": 6401;
      readonly "Experimental": 6401;
      readonly "LedgerTransition": 6401;
      readonly "Query": 6401;
      readonly "ReplayControl": 6401;
      readonly "SessionMechanics": 6401;
      readonly "Subscription": 6401;
    };
    readonly "name": "UnknownHarness";
  },
  {
    readonly "codes": {
      readonly "Declaration": 6402;
      readonly "EventInjection": 6402;
      readonly "Experimental": 6402;
      readonly "LedgerTransition": 6402;
      readonly "Query": 6402;
      readonly "ReplayControl": 6402;
      readonly "SessionMechanics": 6402;
      readonly "Subscription": 6402;
    };
    readonly "name": "InvalidProgramPath";
  },
  {
    readonly "codes": {
      readonly "Declaration": 6403;
      readonly "EventInjection": 6403;
      readonly "Experimental": 6403;
      readonly "LedgerTransition": 6403;
      readonly "Query": 6403;
      readonly "ReplayControl": 6403;
      readonly "SessionMechanics": 6403;
      readonly "Subscription": 6403;
    };
    readonly "name": "ProgramNotExecutable";
  },
  {
    readonly "codes": {
      readonly "Declaration": 6404;
      readonly "EventInjection": 6404;
      readonly "Experimental": 6404;
      readonly "LedgerTransition": 6404;
      readonly "Query": 6404;
      readonly "ReplayControl": 6404;
      readonly "SessionMechanics": 6404;
      readonly "Subscription": 6404;
    };
    readonly "name": "InvalidAccountId";
  },
  {
    readonly "codes": {
      readonly "Declaration": 6405;
      readonly "EventInjection": 6405;
      readonly "Experimental": 6405;
      readonly "LedgerTransition": 6405;
      readonly "Query": 6405;
      readonly "ReplayControl": 6405;
      readonly "SessionMechanics": 6405;
      readonly "Subscription": 6405;
    };
    readonly "name": "InvalidAccountHome";
  },
  {
    readonly "codes": {
      readonly "Declaration": 6406;
      readonly "EventInjection": 6406;
      readonly "Experimental": 6406;
      readonly "LedgerTransition": 6406;
      readonly "Query": 6406;
      readonly "ReplayControl": 6406;
      readonly "SessionMechanics": 6406;
      readonly "Subscription": 6406;
    };
    readonly "name": "DuplicateAccount";
  },
  {
    readonly "codes": {
      readonly "Declaration": 6407;
      readonly "EventInjection": 6407;
      readonly "Experimental": 6407;
      readonly "LedgerTransition": 6407;
      readonly "Query": 6407;
      readonly "ReplayControl": 6407;
      readonly "SessionMechanics": 6407;
      readonly "Subscription": 6407;
    };
    readonly "name": "AccountHomeUnavailable";
  },
  {
    readonly "codes": {
      readonly "Declaration": 6408;
      readonly "EventInjection": 6408;
      readonly "Experimental": 6408;
      readonly "LedgerTransition": 6408;
      readonly "Query": 6408;
      readonly "ReplayControl": 6408;
      readonly "SessionMechanics": 6408;
      readonly "Subscription": 6408;
    };
    readonly "name": "AccountSessionPathConflict";
  },
  {
    readonly "codes": {
      readonly "Declaration": 6409;
      readonly "EventInjection": 6409;
      readonly "Experimental": 6409;
      readonly "LedgerTransition": 6409;
      readonly "Query": 6409;
      readonly "ReplayControl": 6409;
      readonly "SessionMechanics": 6409;
      readonly "Subscription": 6409;
    };
    readonly "name": "AccountPoolUnsupported";
  },
  {
    readonly "codes": {
      readonly "Declaration": 6410;
      readonly "EventInjection": 6410;
      readonly "Experimental": 6410;
      readonly "LedgerTransition": 6410;
      readonly "Query": 6410;
      readonly "ReplayControl": 6410;
      readonly "SessionMechanics": 6410;
      readonly "Subscription": 6410;
    };
    readonly "name": "AccountHomeSettingMissing";
  },
  {
    readonly "codes": {
      readonly "Declaration": 6411;
      readonly "EventInjection": 6411;
      readonly "Experimental": 6411;
      readonly "LedgerTransition": 6411;
      readonly "Query": 6411;
      readonly "ReplayControl": 6411;
      readonly "SessionMechanics": 6411;
      readonly "Subscription": 6411;
    };
    readonly "name": "EmptyAccountPool";
  },
  {
    readonly "codes": {
      readonly "Declaration": 6412;
      readonly "EventInjection": 6412;
      readonly "Experimental": 6412;
      readonly "LedgerTransition": 6412;
      readonly "Query": 6412;
      readonly "ReplayControl": 6412;
      readonly "SessionMechanics": 6412;
      readonly "Subscription": 6412;
    };
    readonly "name": "TerminalDeclarationRefused";
  },
  {
    readonly "codes": {
      readonly "Declaration": 6413;
      readonly "EventInjection": 6413;
      readonly "Experimental": 6413;
      readonly "LedgerTransition": 6413;
      readonly "Query": 6413;
      readonly "ReplayControl": 6413;
      readonly "SessionMechanics": 6413;
      readonly "Subscription": 6413;
    };
    readonly "name": "HarnessPathReadFailed";
  },
  {
    readonly "codes": {
      readonly "Declaration": 6414;
      readonly "EventInjection": 6414;
      readonly "Experimental": 6414;
      readonly "LedgerTransition": 6414;
      readonly "Query": 6414;
      readonly "ReplayControl": 6414;
      readonly "SessionMechanics": 6414;
      readonly "Subscription": 6414;
    };
    readonly "name": "HarnessVersionUnsupported";
  },
  {
    readonly "codes": {
      readonly "Lifecycle": 4;
    };
    readonly "name": "AlreadyRunning";
  },
  {
    readonly "codes": {
      readonly "Lifecycle": 7;
    };
    readonly "name": "RuntimeOpenFailed";
  },
  {
    readonly "codes": {
      readonly "Lifecycle": 8;
    };
    readonly "name": "LifecyclePersistenceFailed";
  },
  {
    readonly "codes": {
      readonly "Lifecycle": 9;
    };
    readonly "name": "DesiredRunningUnavailable";
  },
  {
    readonly "codes": {
      readonly "Declaration": 38;
      readonly "EventInjection": 38;
      readonly "Experimental": 38;
      readonly "LedgerTransition": 38;
      readonly "Lifecycle": 16;
      readonly "Query": 38;
      readonly "ReplayControl": 38;
      readonly "SessionMechanics": 38;
      readonly "Subscription": 38;
    };
    readonly "name": "PipelineUnavailable";
  },
  {
    readonly "codes": {
      readonly "Declaration": 39;
      readonly "EventInjection": 39;
      readonly "Experimental": 39;
      readonly "LedgerTransition": 39;
      readonly "Query": 39;
      readonly "ReplayControl": 39;
      readonly "SessionMechanics": 39;
      readonly "Subscription": 39;
    };
    readonly "name": "PipelineNotCreated";
  },
  {
    readonly "codes": {
      readonly "Declaration": 40;
      readonly "EventInjection": 40;
      readonly "Experimental": 40;
      readonly "LedgerTransition": 40;
      readonly "Query": 40;
      readonly "ReplayControl": 40;
      readonly "SessionMechanics": 40;
      readonly "Subscription": 40;
    };
    readonly "name": "CreationOutcomeUnknown";
  },
  {
    readonly "codes": {
      readonly "Declaration": 41;
      readonly "EventInjection": 41;
      readonly "Experimental": 41;
      readonly "LedgerTransition": 41;
      readonly "Query": 41;
      readonly "ReplayControl": 41;
      readonly "SessionMechanics": 41;
      readonly "Subscription": 41;
    };
    readonly "name": "QueryUnanswered";
  },
  {
    readonly "codes": {
      readonly "Declaration": 42;
      readonly "EventInjection": 42;
      readonly "Experimental": 42;
      readonly "LedgerTransition": 42;
      readonly "Query": 42;
      readonly "ReplayControl": 42;
      readonly "SessionMechanics": 42;
      readonly "Subscription": 42;
    };
    readonly "name": "ForeignPipeline";
  },
  {
    readonly "codes": {
      readonly "Declaration": 43;
      readonly "EventInjection": 43;
      readonly "Experimental": 43;
      readonly "LedgerTransition": 43;
      readonly "Query": 43;
      readonly "ReplayControl": 43;
      readonly "SessionMechanics": 43;
      readonly "Subscription": 43;
    };
    readonly "name": "IdempotencyConflict";
  },
  {
    readonly "codes": {
      readonly "Declaration": 44;
      readonly "EventInjection": 44;
      readonly "Experimental": 44;
      readonly "LedgerTransition": 44;
      readonly "Query": 44;
      readonly "ReplayControl": 44;
      readonly "SessionMechanics": 44;
      readonly "Subscription": 44;
    };
    readonly "name": "CommitFrameTooLarge";
  },
  {
    readonly "codes": {
      readonly "Declaration": 46;
      readonly "EventInjection": 46;
      readonly "Experimental": 46;
      readonly "LedgerTransition": 46;
      readonly "Query": 46;
      readonly "ReplayControl": 46;
      readonly "SessionMechanics": 46;
      readonly "Subscription": 46;
    };
    readonly "name": "ApprovalDenied";
  },
  {
    readonly "codes": {
      readonly "Declaration": 47;
      readonly "EventInjection": 47;
      readonly "Experimental": 47;
      readonly "LedgerTransition": 47;
      readonly "Query": 47;
      readonly "ReplayControl": 47;
      readonly "SessionMechanics": 47;
      readonly "Subscription": 47;
    };
    readonly "name": "UnknownQuestion";
  },
  {
    readonly "codes": {
      readonly "Declaration": 48;
      readonly "EventInjection": 48;
      readonly "Experimental": 48;
      readonly "LedgerTransition": 48;
      readonly "Lifecycle": 17;
      readonly "Query": 48;
      readonly "ReplayControl": 48;
      readonly "SessionMechanics": 48;
      readonly "Subscription": 48;
    };
    readonly "name": "TargetMismatch";
  },
  {
    readonly "codes": {
      readonly "Declaration": 49;
      readonly "EventInjection": 49;
      readonly "Experimental": 49;
      readonly "LedgerTransition": 49;
      readonly "Query": 49;
      readonly "ReplayControl": 49;
      readonly "SessionMechanics": 49;
      readonly "Subscription": 49;
    };
    readonly "name": "IncompatibleConnection";
  },
];
export declare const BoundaryActivationRejection: readonly [
  "boundary_disagrees_with_derivation",
  "stale_boundary_generation",
  "boundary_leaf_unresolved",
  "request_not_injectable",
  "duplicate_primary_output",
];
export declare const MoveToScopeRejection: readonly [
  "empty_move_set",
  "source_unresolved",
  "target_scope_unresolved",
  "target_scope_is_template",
  "local_collision_in_target",
  "boundary_synthesis_refused",
  "boundary_actor_immovable",
  "would_nest_into_self",
  "reserved_local_spelling",
];
export declare const Relation: readonly [
  {
    readonly "name": "Before";
    readonly "tag": 1;
  },
  {
    readonly "name": "After";
    readonly "tag": 2;
  },
];
export declare const Axis: readonly [
  {
    readonly "name": "Horizontal";
    readonly "tag": 1;
  },
  {
    readonly "name": "Vertical";
    readonly "tag": 2;
  },
];
export declare const AnnotationKind: readonly [
  {
    readonly "name": "Note";
    readonly "tag": 1;
  },
  {
    readonly "name": "Backdrop";
    readonly "tag": 2;
  },
];
export declare const GraphPresentationRole: readonly [
  {
    readonly "argument": null;
    readonly "name": "Instrument";
    readonly "tag": 1;
  },
  {
    readonly "argument": null;
    readonly "name": "InlineOperation";
    readonly "tag": 2;
  },
  {
    readonly "argument": "source";
    readonly "name": "SystemBoundary";
    readonly "tag": 3;
  },
  {
    readonly "argument": "sink";
    readonly "name": "SystemBoundary";
    readonly "tag": 3;
  },
  {
    readonly "argument": "one";
    readonly "name": "Container";
    readonly "tag": 4;
  },
  {
    readonly "argument": "keyed_many";
    readonly "name": "Container";
    readonly "tag": 4;
  },
];
export declare const Required: readonly [
  {
    readonly "name": "Mandatory";
    readonly "tag": 1;
  },
  {
    readonly "name": "Optional";
    readonly "tag": 2;
  },
  {
    readonly "name": "Omittable";
    readonly "tag": 3;
  },
];
export declare const CreateInputRelation: readonly [
  {
    readonly "name": "UniqueObjectValues";
    readonly "tag": 1;
  },
  {
    readonly "name": "ForbiddenWhenPresent";
    readonly "tag": 3;
  },
  {
    readonly "name": "StartsWhen";
    readonly "tag": 4;
  },
  {
    readonly "name": "RequiresValue";
    readonly "tag": 5;
  },
];
export declare const ConfigConstraint: readonly [
  {
    readonly "name": "Interval";
    readonly "tag": 1;
  },
  {
    readonly "name": "IntegerCount";
    readonly "tag": 2;
  },
  {
    readonly "name": "FiniteNumber";
    readonly "tag": 3;
  },
  {
    readonly "name": "ClosedUnitInterval";
    readonly "tag": 4;
  },
  {
    readonly "name": "ClosedTags";
    readonly "tag": 5;
  },
  {
    readonly "name": "CanonicalText";
    readonly "tag": 6;
  },
  {
    readonly "name": "CanonicalTypeExpr";
    readonly "tag": 7;
  },
  {
    readonly "name": "ExactPayloadPath";
    readonly "tag": 8;
  },
  {
    readonly "name": "CanonicalBaseStream";
    readonly "tag": 9;
  },
  {
    readonly "name": "IntervalList";
    readonly "tag": 10;
  },
  {
    readonly "name": "TextWithSuggestions";
    readonly "tag": 11;
  },
];
export declare const CreateInputState: readonly [
  {
    readonly "name": "NotRequired";
    readonly "tag": 1;
  },
  {
    readonly "name": "Authoring";
    readonly "tag": 2;
  },
];
export declare const CreateAdmission: readonly [
  {
    readonly "name": "Accepted";
    readonly "tag": 1;
  },
  {
    readonly "name": "Missing";
    readonly "tag": 2;
  },
];
export declare const IntervalDomain: readonly [
  "milliseconds",
  "nonzero_milliseconds",
];
export declare const TextDomain: readonly [
  "label",
  "name",
  "tool_name",
  "model_provider_name",
  "model_name",
];
export declare const APPROVAL_VALUES: readonly [
  "none",
  "required",
];
export declare const LifecycleWord: readonly [
  {
    readonly "as_str": "standing";
    readonly "pipeline_stands": true;
  },
  {
    readonly "as_str": "activation_failed";
    readonly "pipeline_stands": false;
  },
  {
    readonly "as_str": "revision_adoption_failed";
    readonly "pipeline_stands": true;
  },
  {
    readonly "as_str": "recovery_failed";
    readonly "pipeline_stands": false;
  },
];
export declare const BuiltinObservationName: readonly [
  {
    readonly "as_str": "DeliveryOccurrence";
    readonly "name": "DeliveryOccurrence";
    readonly "tag": 0;
  },
  {
    readonly "as_str": "DeliveryException";
    readonly "name": "DeliveryException";
    readonly "tag": 1;
  },
  {
    readonly "as_str": "ProcessingDisposition";
    readonly "name": "ProcessingDisposition";
    readonly "tag": 2;
  },
  {
    readonly "as_str": "AdmissionDelay";
    readonly "name": "AdmissionDelay";
    readonly "tag": 3;
  },
  {
    readonly "as_str": "DeadLetterEntry";
    readonly "name": "DeadLetterEntry";
    readonly "tag": 4;
  },
  {
    readonly "as_str": "EffectItem";
    readonly "name": "EffectItem";
    readonly "tag": 5;
  },
  {
    readonly "as_str": "EffectFailed";
    readonly "name": "EffectFailed";
    readonly "tag": 6;
  },
  {
    readonly "as_str": "IncarnationTransition";
    readonly "name": "IncarnationTransition";
    readonly "tag": 7;
  },
  {
    readonly "as_str": "ActivationOutcome";
    readonly "name": "ActivationOutcome";
    readonly "tag": 8;
  },
  {
    readonly "as_str": "ApprovalSettlement";
    readonly "name": "ApprovalSettlement";
    readonly "tag": 9;
  },
  {
    readonly "as_str": "OperationTransition";
    readonly "name": "OperationTransition";
    readonly "tag": 10;
  },
  {
    readonly "as_str": "CausalChain";
    readonly "name": "CausalChain";
    readonly "tag": 11;
  },
  {
    readonly "as_str": "BoundaryDelayExceeded";
    readonly "name": "BoundaryDelayExceeded";
    readonly "tag": 12;
  },
  {
    readonly "as_str": "EditAttribution";
    readonly "name": "EditAttribution";
    readonly "tag": 14;
  },
  {
    readonly "as_str": "RoutingDecision";
    readonly "name": "RoutingDecision";
    readonly "tag": 15;
  },
  {
    readonly "as_str": "CustodyClaim";
    readonly "name": "CustodyClaim";
    readonly "tag": 16;
  },
  {
    readonly "as_str": "SessionTransition";
    readonly "name": "SessionTransition";
    readonly "tag": 17;
  },
  {
    readonly "as_str": "SubscriptionTransition";
    readonly "name": "SubscriptionTransition";
    readonly "tag": 18;
  },
  {
    readonly "as_str": "StoreAppend";
    readonly "name": "StoreAppend";
    readonly "tag": 19;
  },
  {
    readonly "as_str": "RegistrationLoaded";
    readonly "name": "RegistrationLoaded";
    readonly "tag": 20;
  },
  {
    readonly "as_str": "DiagnosticOccurrence";
    readonly "name": "DiagnosticOccurrence";
    readonly "tag": 21;
  },
  {
    readonly "as_str": "actor";
    readonly "name": "Actor";
    readonly "tag": 22;
  },
  {
    readonly "as_str": "incarnation";
    readonly "name": "Incarnation";
    readonly "tag": 23;
  },
  {
    readonly "as_str": "scope";
    readonly "name": "Scope";
    readonly "tag": 24;
  },
  {
    readonly "as_str": "operation";
    readonly "name": "Operation";
    readonly "tag": 25;
  },
  {
    readonly "as_str": "replay_session";
    readonly "name": "ReplaySession";
    readonly "tag": 26;
  },
  {
    readonly "as_str": "tally";
    readonly "name": "Tally";
    readonly "tag": 27;
  },
  {
    readonly "as_str": "plane";
    readonly "name": "Plane";
    readonly "tag": 28;
  },
  {
    readonly "as_str": "progress";
    readonly "name": "Progress";
    readonly "tag": 29;
  },
  {
    readonly "as_str": "density";
    readonly "name": "Density";
    readonly "tag": 30;
  },
  {
    readonly "as_str": "floor";
    readonly "name": "Floor";
    readonly "tag": 31;
  },
  {
    readonly "as_str": "edge";
    readonly "name": "Edge";
    readonly "tag": 32;
  },
  {
    readonly "as_str": "binding";
    readonly "name": "Binding";
    readonly "tag": 33;
  },
  {
    readonly "as_str": "storage";
    readonly "name": "Storage";
    readonly "tag": 34;
  },
  {
    readonly "as_str": "boundary_growth";
    readonly "name": "BoundaryGrowth";
    readonly "tag": 35;
  },
  {
    readonly "as_str": "instance_transition";
    readonly "name": "InstanceTransition";
    readonly "tag": 36;
  },
  {
    readonly "as_str": "restart";
    readonly "name": "Restart";
    readonly "tag": 38;
  },
  {
    readonly "as_str": "daemon_shutdown";
    readonly "name": "DaemonShutdown";
    readonly "tag": 39;
  },
  {
    readonly "as_str": "stream_start";
    readonly "name": "StreamStart";
    readonly "tag": 40;
  },
  {
    readonly "as_str": "system_activation_outcome";
    readonly "name": "SystemActivationOutcome";
    readonly "tag": 41;
  },
  {
    readonly "as_str": "system_revision_adoption_outcome";
    readonly "name": "SystemRevisionAdoptionOutcome";
    readonly "tag": 42;
  },
  {
    readonly "as_str": "system_recovery_outcome";
    readonly "name": "SystemRecoveryOutcome";
    readonly "tag": 43;
  },
  {
    readonly "as_str": "system_pause_accepted";
    readonly "name": "SystemPauseAccepted";
    readonly "tag": 44;
  },
  {
    readonly "as_str": "system_resume_accepted";
    readonly "name": "SystemResumeAccepted";
    readonly "tag": 45;
  },
  {
    readonly "as_str": "system_record_rejected";
    readonly "name": "SystemRecordRejected";
    readonly "tag": 46;
  },
  {
    readonly "as_str": "edit_accepted";
    readonly "name": "EditAccepted";
    readonly "tag": 47;
  },
  {
    readonly "as_str": "edit_rejected";
    readonly "name": "EditRejected";
    readonly "tag": 48;
  },
];
export declare const SystemFactKind: readonly [
  {
    readonly "as_str": "Manifest";
    readonly "name": "Manifest";
    readonly "tag": 1;
  },
  {
    readonly "as_str": "StreamStart";
    readonly "name": "StreamStart";
    readonly "tag": 3;
  },
  {
    readonly "as_str": "Restart";
    readonly "name": "Restart";
    readonly "tag": 4;
  },
  {
    readonly "as_str": "Health";
    readonly "name": "Health";
    readonly "tag": 5;
  },
  {
    readonly "as_str": "ActivationOutcome";
    readonly "name": "ActivationOutcome";
    readonly "tag": 6;
  },
  {
    readonly "as_str": "RevisionAdoptionOutcome";
    readonly "name": "RevisionAdoptionOutcome";
    readonly "tag": 7;
  },
  {
    readonly "as_str": "RecoveryOutcome";
    readonly "name": "RecoveryOutcome";
    readonly "tag": 8;
  },
  {
    readonly "as_str": "PauseAccepted";
    readonly "name": "PauseAccepted";
    readonly "tag": 9;
  },
  {
    readonly "as_str": "ResumeAccepted";
    readonly "name": "ResumeAccepted";
    readonly "tag": 10;
  },
  {
    readonly "as_str": "DaemonShutdown";
    readonly "name": "DaemonShutdown";
    readonly "tag": 11;
  },
  {
    readonly "as_str": "DeadLetterEntry";
    readonly "name": "DeadLetterEntry";
    readonly "tag": 12;
  },
  {
    readonly "as_str": "RecordRejected";
    readonly "name": "RecordRejected";
    readonly "tag": 13;
  },
];
export declare const ActorHealthState: readonly [
  "running",
  "waiting",
  "backpressure",
  "failed",
  "stopped",
];
export declare const ActorHealthReasonCode: readonly [
  {
    readonly "as_str": "poisoned";
    readonly "waits": false;
  },
  {
    readonly "as_str": "source_failure";
    readonly "waits": false;
  },
  {
    readonly "as_str": "capacity";
    readonly "waits": false;
  },
  {
    readonly "as_str": "activation_failed";
    readonly "waits": false;
  },
  {
    readonly "as_str": "recovery_refused";
    readonly "waits": false;
  },
  {
    readonly "as_str": "kernel_fault";
    readonly "waits": false;
  },
  {
    readonly "as_str": "harness_unbound";
    readonly "waits": true;
  },
  {
    readonly "as_str": "harness_unusable";
    readonly "waits": true;
  },
  {
    readonly "as_str": "config_unresolved";
    readonly "waits": true;
  },
  {
    readonly "as_str": "hook_channel_pending";
    readonly "waits": true;
  },
  {
    readonly "as_str": "quota_exhausted";
    readonly "waits": true;
  },
  {
    readonly "as_str": "authentication_required";
    readonly "waits": true;
  },
  {
    readonly "as_str": "terminal_unbound";
    readonly "waits": true;
  },
  {
    readonly "as_str": "terminal_unusable";
    readonly "waits": true;
  },
  {
    readonly "as_str": "session_refused";
    readonly "waits": true;
  },
  {
    readonly "as_str": "session_ended";
    readonly "waits": true;
  },
  {
    readonly "as_str": "edit_pending";
    readonly "waits": true;
  },
  {
    readonly "as_str": "input_line_dirty";
    readonly "waits": true;
  },
  {
    readonly "as_str": "question_pending";
    readonly "waits": true;
  },
  {
    readonly "as_str": "endpoint_unbound";
    readonly "waits": true;
  },
  {
    readonly "as_str": "harness_version_unsupported";
    readonly "waits": true;
  },
];
export declare const ApprovalSummaryUnavailable: readonly [
  {
    readonly "name": "ProductEffectSummaryIsUnit";
    readonly "tag": 1;
  },
  {
    readonly "name": "EffectProjectionFailed";
    readonly "tag": 2;
  },
  {
    readonly "name": "RangeFromConfigReference";
    readonly "tag": 3;
  },
];
export declare const ApprovalEffectKind: readonly [
  {
    readonly "name": "Http";
    readonly "tag": 1;
  },
  {
    readonly "name": "FileRead";
    readonly "tag": 2;
  },
  {
    readonly "name": "FileWrite";
    readonly "tag": 3;
  },
  {
    readonly "name": "Spawn";
    readonly "tag": 4;
  },
  {
    readonly "name": "Notify";
    readonly "tag": 5;
  },
  {
    readonly "name": "AgentInvoke";
    readonly "tag": 6;
  },
  {
    readonly "name": "HarnessSend";
    readonly "tag": 7;
  },
  {
    readonly "name": "Edit";
    readonly "tag": 8;
  },
];
export declare const ApprovalDecisionKind: readonly [
  "approved",
  "denied",
];
export declare const PreprocessKind: readonly [
  "map",
  "filter",
  "bang",
  "parse",
  "flatten",
  "encode",
];
export declare const DeadLetterReasonKind: readonly [
  "processing",
  "outcome_unclaimed",
  "destination_gone",
  "poisoned",
  "actor_declared",
  "capacity",
  "sender_retired",
];
export declare const LifecyclePhase: readonly [
  {
    readonly "name": "Draining";
    readonly "tag": 1;
  },
  {
    readonly "name": "AdmissionClosed";
    readonly "tag": 2;
  },
  {
    readonly "name": "Terminated";
    readonly "tag": 3;
  },
  {
    readonly "name": "Prepared";
    readonly "tag": 4;
  },
  {
    readonly "name": "Activated";
    readonly "tag": 5;
  },
  {
    readonly "name": "Restarted";
    readonly "tag": 6;
  },
  {
    readonly "name": "ConfigRestarted";
    readonly "tag": 7;
  },
  {
    readonly "name": "Abandoned";
    readonly "tag": 8;
  },
  {
    readonly "name": "ResumeDenied";
    readonly "tag": 9;
  },
  {
    readonly "name": "ConfigApplied";
    readonly "tag": 10;
  },
];
export declare const PauseMode: readonly [
  {
    readonly "name": "Pause";
    readonly "tag": 1;
  },
  {
    readonly "name": "ForcePause";
    readonly "tag": 2;
  },
];
export declare const LifecycleAccepted: readonly [
  {
    readonly "name": "Resumed";
    readonly "tag": 1;
  },
  {
    readonly "name": "Paused";
    readonly "tag": 2;
  },
];
export declare const SubscriptionFrame: readonly [
  {
    readonly "name": "Lossless";
    readonly "tag": 1;
  },
  {
    readonly "name": "Conflated";
    readonly "tag": 2;
  },
  {
    readonly "name": "Credit";
    readonly "tag": 3;
  },
  {
    readonly "name": "RetentionComplete";
    readonly "tag": 4;
  },
  {
    readonly "name": "Signal";
    readonly "tag": 5;
  },
];
export declare const FrameOrigin: readonly [
  {
    readonly "name": "Retained";
    readonly "tag": 1;
  },
  {
    readonly "name": "Live";
    readonly "tag": 2;
  },
];
export declare const SubscriptionEndReason: readonly [
  {
    readonly "name": "ByClient";
    readonly "tag": 1;
  },
  {
    readonly "name": "ConsumerBehind";
    readonly "tag": 2;
  },
  {
    readonly "name": "TargetGone";
    readonly "tag": 3;
  },
  {
    readonly "name": "Withdrawn";
    readonly "tag": 4;
  },
  {
    readonly "name": "SessionClosed";
    readonly "tag": 5;
  },
  {
    readonly "name": "ResetRequired";
    readonly "tag": 6;
  },
  {
    readonly "name": "ScopeGone";
    readonly "tag": 7;
  },
  {
    readonly "name": "IncompatibleClient";
    readonly "tag": 8;
  },
  {
    readonly "name": "Complete";
    readonly "tag": 9;
  },
];
export declare const ProductCapabilityCondition: readonly [
  {
    readonly "name": "Always";
    readonly "tag": 1;
  },
  {
    readonly "name": "ConfigPresent";
    readonly "tag": 2;
  },
  {
    readonly "name": "ConfigEquals";
    readonly "tag": 3;
  },
  {
    readonly "name": "ConfigAbsent";
    readonly "tag": 4;
  },
];
export declare const ProductCapabilityAuthority: readonly [
  {
    readonly "name": "ProductExecutionProfile";
    readonly "tag": 1;
  },
];
export declare const ProductCapabilityDecision: readonly [
  {
    readonly "name": "Allowed";
    readonly "tag": 1;
  },
  {
    readonly "name": "Denied";
    readonly "tag": 2;
  },
];
export declare const ProductCapabilitySubject: readonly [
  {
    readonly "name": "AgentHarness";
    readonly "tag": 1;
  },
];
export declare const Exit: readonly [
  {
    readonly "name": "None";
    readonly "tag": 0;
  },
  {
    readonly "name": "Failed";
    readonly "tag": 1;
  },
  {
    readonly "name": "FixRequest";
    readonly "tag": 2;
  },
  {
    readonly "name": "ChooseLocation";
    readonly "tag": 3;
  },
  {
    readonly "name": "Wait";
    readonly "tag": 4;
  },
];
export declare const Ceilings: {
  readonly "Identity": {
    readonly "max_bytes": 1048576;
    readonly "max_container_entries": 65535;
    readonly "max_depth": 64;
    readonly "max_string_bytes": 1048576;
  };
  readonly "Wire": {
    readonly "max_bytes": 1048576;
    readonly "max_container_entries": 65535;
    readonly "max_depth": 64;
    readonly "max_string_bytes": 1048576;
  };
};
export declare const DEFAULT_WIRE_CAPACITY: 64;
export declare const MAX_SEGMENT_BODY_BYTES: 65536;
export declare const PORT_SHAPE_MAX_DEPTH: 16;
export declare const PORT_OBJECT_MAX_FIELDS: 64;
export declare const OWNER_LOCAL_SOCKET_NAME: "daemon.sock";
export declare const MAX_LIVE_CORRELATIONS: 4096;
export declare const TIMELINE_MAX_BINS: 4096;
export declare const MAX_REASSEMBLED_BODY_BYTES: 16777216;
export declare const QueryId: {
  readonly "ActorCatalog": {
    readonly "name": "actor.catalog";
    readonly "paging": "None";
  };
  readonly "ActorConfigurationAdmission": {
    readonly "name": "actor.configure-admission";
    readonly "paging": "None";
  };
  readonly "ActorCreateAdmission": {
    readonly "name": "actor.create-admission";
    readonly "paging": "None";
  };
  readonly "ActorCreateInputs": {
    readonly "name": "actor.create-inputs";
    readonly "paging": "None";
  };
  readonly "ActorEvents": {
    readonly "name": "actor.events";
    readonly "paging": "OptionalImmutableCursor";
  };
  readonly "ActorLatestEmissions": {
    readonly "name": "actor.latest-emissions";
    readonly "paging": "OptionalImmutableCursor";
  };
  readonly "ActorLatestReceived": {
    readonly "name": "actor.latest-received";
    readonly "paging": "None";
  };
  readonly "AgentHarnessCandidates": {
    readonly "name": "agent.harness-candidates";
    readonly "paging": "None";
  };
  readonly "AgentHarnesses": {
    readonly "name": "agent.harnesses";
    readonly "paging": "None";
  };
  readonly "AgentTerminals": {
    readonly "name": "agent.terminals";
    readonly "paging": "None";
  };
  readonly "ArrivalPreprocess": {
    readonly "name": "arrival.preprocess";
    readonly "paging": "None";
  };
  readonly "ArrivalScan": {
    readonly "name": "arrival.scan";
    readonly "paging": "OptionalImmutableCursor";
  };
  readonly "AuthoringActorAccess": {
    readonly "name": "authoring.actor-access";
    readonly "paging": "None";
  };
  readonly "AuthoringActorPorts": {
    readonly "name": "authoring.actor-ports";
    readonly "paging": "None";
  };
  readonly "AuthoringEditAdmission": {
    readonly "name": "authoring.edit-admission";
    readonly "paging": "None";
  };
  readonly "AuthoringSnapshot": {
    readonly "name": "authoring-snapshot";
    readonly "paging": "OptionalRetainedCursor";
  };
  readonly "Catalog": {
    readonly "name": "query.catalog";
    readonly "paging": "None";
  };
  readonly "DaemonHarnesses": {
    readonly "name": "daemon.harnesses";
    readonly "paging": "None";
  };
  readonly "DaemonHealth": {
    readonly "name": "daemon.health";
    readonly "paging": "None";
  };
  readonly "DeadLetters": {
    readonly "name": "dead.letters";
    readonly "paging": "OptionalImmutableCursor";
  };
  readonly "ObservationScan": {
    readonly "name": "observation-scan";
    readonly "paging": "OptionalImmutableCursor";
  };
  readonly "PipelineHealth": {
    readonly "name": "pipeline.health";
    readonly "paging": "None";
  };
  readonly "PipelineRoots": {
    readonly "name": "pipeline.roots";
    readonly "paging": "None";
  };
  readonly "Pipelines": {
    readonly "name": "pipelines";
    readonly "paging": "None";
  };
  readonly "Presentation": {
    readonly "name": "structure.presentation";
    readonly "paging": "None";
  };
  readonly "Records": {
    readonly "name": "records";
    readonly "paging": "OptionalImmutableCursor";
  };
  readonly "Rollup": {
    readonly "name": "display.rollup";
    readonly "paging": "None";
  };
  readonly "RuntimeApprovals": {
    readonly "name": "runtime.approvals";
    readonly "paging": "OptionalImmutableCursor";
  };
  readonly "TimelineAt": {
    readonly "name": "timeline.at";
    readonly "paging": "None";
  };
  readonly "TimelineBins": {
    readonly "name": "timeline.bins";
    readonly "paging": "None";
  };
  readonly "Transitions": {
    readonly "name": "instance.transitions";
    readonly "paging": "OptionalImmutableCursor";
  };
};
export declare const SubscriptionTarget: {
  readonly "ActorEvents": {
    readonly "delivery": "Credit";
    readonly "name": "actor.events";
  };
  readonly "AuthoringCommits": {
    readonly "delivery": "Credit";
    readonly "name": "authoring-commits";
  };
  readonly "DisplayFrames": {
    readonly "delivery": "Credit";
    readonly "name": "display.frames";
  };
  readonly "EdgeDepths": {
    readonly "delivery": "Credit";
    readonly "name": "edge.depths";
  };
  readonly "PipelineRoots": {
    readonly "delivery": "Credit";
    readonly "name": "pipeline.roots";
  };
  readonly "Records": {
    readonly "delivery": "Credit";
    readonly "name": "records";
  };
  readonly "SessionSignal": {
    readonly "delivery": "Credit";
    readonly "name": "agent.signal";
  };
};
export declare const TimelineMarkKind: readonly [
  "edit",
  "restart",
  "pause",
  "resume",
];
export declare const BaseShape: readonly [
  "null",
  "bool",
  "int",
  "float",
  "string",
  "bytes",
  "uint",
];
export declare const EvalMode: readonly [
  "transform",
  "predicate",
  "number",
  "reduce",
];
