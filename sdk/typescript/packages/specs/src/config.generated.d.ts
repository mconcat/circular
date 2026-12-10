import type { CircularValue } from "@circular/protocol";

export interface ActorConfigTable {
  /** UniqueObjectValues{at: [["1n","cases"]]} */
  readonly "route": {
    /** ExactPayloadPath */
    readonly "at": ReadonlyArray<CircularValue>;
    readonly "cases": Record<string, CircularValue>;
  };
  readonly "pipeline_actor": null;
  readonly "debounce": {
    /** Interval(milliseconds) */
    readonly "quiet_window": bigint;
  };
  readonly "alert": {
    /** Interval(nonzero_milliseconds) */
    readonly "firing_delay": bigint;
    /** Snippet: predicate; inlets: ["event"] */
    readonly "predicate": string;
    /** Interval(nonzero_milliseconds) */
    readonly "recovery_delay": bigint;
  };
  readonly "tap": null;
  readonly "input": {
    readonly "label": string;
    /** CanonicalBaseStream */
    readonly "shape"?: ReadonlyArray<CircularValue>;
  };
  readonly "output": {
    readonly "label": string;
    /** Default (wire): false */
    readonly "primary"?: boolean;
  };
  readonly "replicator": {
    /** ExactPayloadPath */
    readonly "at": ReadonlyArray<CircularValue>;
    /** IntegerCount{minimum: 1, maximum: null} */
    readonly "capacity": bigint;
    /** Interval(nonzero_milliseconds) */
    readonly "ttl": bigint;
  };
  /** RequiresValue{at: [["1n","result_schema"]], other: [["1n","result"]], value: "json"} */
  /** StartsWhen{at: [["1n","transport"]], start: "pty", when: [["1n","harness"]], values: ["agy","claude","codex","opencode","pi"]} */
  readonly "agent": {
    /** ClosedTags(["control","none","required"]) */
    /** Default (wire): "none" */
    readonly "approval"?: "control" | "none" | "required";
    /** Default (wire): {} */
    readonly "capabilities"?: {
      readonly "Edit"?: {
        /** ClosedTags(["none","required"]) */
        readonly "approval": "none" | "required";
      };
    };
    /** ClosedTags(["agy","claude","codex","opencode","pi"]) */
    readonly "harness": "agy" | "claude" | "codex" | "opencode" | "pi";
    readonly "instructions"?: string;
    readonly "model"?: string;
    /** ClosedTags(["bytes","json","text"]) */
    /** Default (wire): "text" */
    readonly "result"?: "bytes" | "json" | "text";
    readonly "result_schema"?: Record<string, CircularValue>;
    /** Known values: ["tty"]; other text accepted */
    /** Default (wire): "tty" */
    readonly "terminal"?: "tty" | (string & {});
    /** Default (wire): [] */
    readonly "tools"?: CircularValue;
    /** ClosedTags(["pipe","pty"]) */
    readonly "transport"?: "pipe" | "pty";
    readonly "working_folder"?: string;
  };
  readonly "timer": {
    /** Interval(nonzero_milliseconds) */
    readonly "every": bigint;
  };
  readonly "tool_executor": {
    /** Default (wire): {} */
    readonly "capabilities"?: {
      readonly "FsRead"?: {
        /** ClosedTags(["none","required"]) */
        readonly "approval": "none" | "required";
        readonly "roots": ReadonlyArray<string>;
      };
      readonly "FsWrite"?: {
        /** ClosedTags(["none","required"]) */
        readonly "approval": "none" | "required";
        readonly "roots": ReadonlyArray<string>;
      };
      readonly "ProcessSpawn"?: {
        /** ClosedTags(["none","required"]) */
        readonly "approval": "none" | "required";
        /** Default (wire): [] */
        readonly "egress"?: ReadonlyArray<string>;
      };
    };
    /** Default (wire): false */
    readonly "exclusive"?: boolean;
    readonly "tools": Record<string, CircularValue>;
  };
  /** ForbiddenWhenPresent{at: [["1n","webhook_url"]], present: [["1n","program"]]} */
  /** ForbiddenWhenPresent{at: [["1n","webhook_secret"]], present: [["1n","program"]]} */
  /** ForbiddenWhenPresent{at: [["1n","program"]], present: [["1n","webhook_url"]]} */
  /** ForbiddenWhenPresent{at: [["1n","webhook_secret"]], present: [["1n","webhook_url"]]} */
  /** ForbiddenWhenPresent{at: [["1n","program"]], present: [["1n","webhook_secret"]]} */
  /** ForbiddenWhenPresent{at: [["1n","webhook_url"]], present: [["1n","webhook_secret"]]} */
  readonly "notify": {
    readonly "capabilities": {
      readonly "UserNotify": {
        /** ClosedTags(["none","required"]) */
        readonly "approval": "none" | "required";
      };
    };
    /** ClosedTags(["latest","queue","suppress"]) */
    readonly "during_interval": "latest" | "queue" | "suppress";
    /** Interval(milliseconds) */
    readonly "minimum_interval": bigint;
    readonly "program"?: never;
    /** IntervalList(nonzero_milliseconds) */
    readonly "retry_delays"?: ReadonlyArray<bigint>;
    readonly "webhook_secret": string;
    readonly "webhook_url"?: never;
  } | {
    readonly "capabilities": {
      readonly "UserNotify": {
        /** ClosedTags(["none","required"]) */
        readonly "approval": "none" | "required";
      };
    };
    /** ClosedTags(["latest","queue","suppress"]) */
    readonly "during_interval": "latest" | "queue" | "suppress";
    /** Interval(milliseconds) */
    readonly "minimum_interval": bigint;
    readonly "program"?: never;
    /** IntervalList(nonzero_milliseconds) */
    readonly "retry_delays"?: ReadonlyArray<bigint>;
    readonly "webhook_secret"?: never;
    readonly "webhook_url": string;
  } | {
    readonly "capabilities": {
      readonly "UserNotify": {
        /** ClosedTags(["none","required"]) */
        readonly "approval": "none" | "required";
      };
    };
    /** ClosedTags(["latest","queue","suppress"]) */
    readonly "during_interval": "latest" | "queue" | "suppress";
    /** Interval(milliseconds) */
    readonly "minimum_interval": bigint;
    readonly "program": string;
    /** IntervalList(nonzero_milliseconds) */
    readonly "retry_delays"?: ReadonlyArray<bigint>;
    readonly "webhook_secret"?: never;
    readonly "webhook_url"?: never;
  };
  readonly "request": {
    readonly "capabilities": {
      readonly "HttpFetch": {
        /** ClosedTags(["none","required"]) */
        readonly "approval": "none" | "required";
        readonly "hosts"?: ReadonlyArray<string>;
      };
    };
    /** Default (wire): [] */
    readonly "headers"?: ReadonlyArray<{ readonly "name": string; } & Record<string, CircularValue>>;
    /** ClosedTags(["get","post"]) */
    readonly "method": "get" | "post";
    /** IntervalList(nonzero_milliseconds) */
    readonly "retry_delays"?: ReadonlyArray<bigint>;
    readonly "url": string;
  };
  /** RequiresValue{at: [["1n","poll"]], other: [["1n","mode"]], value: "tail"} */
  readonly "file": {
    readonly "capabilities": {
      readonly "FsRead": {
        /** ClosedTags(["none","required"]) */
        readonly "approval": "none" | "required";
        readonly "roots": ReadonlyArray<string>;
      };
      readonly "FsWrite"?: {
        /** ClosedTags(["none","required"]) */
        readonly "approval": "none" | "required";
        readonly "roots": ReadonlyArray<string>;
      };
    };
    /** ClosedTags(["rw","tail"]) */
    /** Default (wire): "rw" */
    readonly "mode"?: "rw" | "tail";
    readonly "path": string;
    /** Interval(nonzero_milliseconds) */
    readonly "poll"?: bigint;
  };
  readonly "otlp": {
    readonly "listen": string;
  };
  readonly "match": null;
  readonly "form": {
    /** CanonicalTypeExpression */
    readonly "fields": ReadonlyArray<CircularValue>;
  };
  readonly "webhook": {
    readonly "bearer_secret"?: string;
    readonly "listen": string;
    /** Default (wire): "/" */
    readonly "path"?: string;
  };
  readonly "text": {
    /** Default (wire): false */
    readonly "emit_on_start"?: boolean;
    /** ClosedTags(["json","text"]) */
    /** Default (wire): "text" */
    readonly "format"?: "json" | "text";
    readonly "text": string;
  };
}
