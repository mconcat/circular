# tool_executor

Takes one tool call, matches its name against a finite allowlist you configure, and runs
the single concrete external effect that allowlist entry describes. The outcome comes back
as one tool result carrying the same call id, which is what an `agent` needs to continue.
This allowlist applies to calls received at `call`. For permission prompts from the harness itself, see the [agent’s approval settings](agent.md#configuration-and-approval).

Press the actor’s name in its scope to review open requests.

## Ports

| Direction | Name | Payload | Required |
| --- | --- | --- | --- |
| Inlet | `call` **(primary)** | `{ id: Bytes, tool: String, arguments: Bytes }`: one tool call | Yes |
| Outlet | `result` **(primary)** | Result envelope: Ok `{ call: Bytes, effect: String, value }`, or Err `{ call: Bytes, effect?: String }` | — |

The number of tools in the allowlist does not change the port set.

### The call

| Field | Type | Meaning |
| --- | --- | --- |
| `id` | Bytes, not empty | The call id. It comes back unchanged as the result's `call`. A String is accepted and read as its UTF-8 bytes. |
| `tool` | String | A key of `tools`. |
| `arguments` | Bytes | For a `spawn` tool, the standard input of the process. For a `file_write` tool, the contents written. A `file_read` tool does not read it. A String is accepted and read as its UTF-8 bytes; pass `b''` when there is nothing to send. |

All three fields must be present. A payload with another shape — `name` in place of
`tool`, or an object as `arguments` — produces no external effect. If its `id` can be
read, `result` answers that call with Err and the `input_out_of_domain` processing cause.
If the actor cannot read `id`, it records the original input as rejected with reason `input_out_of_domain`. A `tool` that is not a key of `tools` receives Err with `domain_rejected`.

An `agent`'s `tool_request` outlet already emits calls in this shape. To build a call on a
wire, use CEL bytes literals in a `map`:

```ts
breach.out.transition
  .map("{'id': b'rollback-1', 'tool': 'remediate', 'arguments': b''}")
  .into(tools.in.call);
```

### The result

| Field | Type | Meaning |
| --- | --- | --- |
| `call` | Bytes | The `id` of the call this result answers. |
| `effect` | String | `"file_read"`, `"file_write"` or `"spawn"`; absent when the rejection did not select an effect. |
| `value` | — | Only present on Ok. File reads return Bytes. File writes return the number of bytes written as a UInt. A spawn result has the form `{ exit: Int, stdout: Bytes, stderr: Bytes, egress_denied: [{ at: String, count: UInt }], truncated: Bool }`. `egress_denied` gives the number of proxy refusals for each `at` during the call. The list is empty if the proxy refused nothing. |

A spawn result keeps the first 65,536 bytes of each output stream. `truncated` is `true`
if either stream exceeds that limit and `false` otherwise. A truncated result still carries the
process exit code in an Ok envelope.

Success and failure belong to the envelope, not to an `ok` field in the body.
Connect `result` directly to `agent.tool_result` to return either outcome to the caller.
For other consumers, `match` splits the envelope into `ok` and `err` outlets.

`actor.events` records each emission's `result` as `[UInt(1)]` for Ok or
`[UInt(2), reason]` for Err. A processing reason is `{ code: "processing", detail }`.
Its `detail` is `["input_out_of_domain"]`, `["domain_rejected"]`, or
`["effect_failed", [failureKind, failureDetail]]` for an effect failure. The original effect
failure kind and detail are preserved. For example, `parameter_denied` carries the
capability's name (`fs_read`, `fs_write`, `process_spawn`), and `diverged` carries
`missing_record` or `effect_mismatch`. The failure body contains only `call`
and, when selected, `effect`; it contains no failure string `value` or `detail` copy.

## Configuration

| Key | Type | Required | Meaning |
| --- | --- | --- | --- |
| `tools` | Object: tool name → effect template | **Yes — no default** | Each key names a tool. Its value is a template for one effect. For example, `read_log` can use `file_read` with a path. |
| `capabilities` | `{ FsRead?, FsWrite?, ProcessSpawn? }` | **Yes when `tools` uses those effects** | One grant per effect the tools use. The grants are `FsRead: { approval, roots }` for a `file_read` tool, `FsWrite: { approval, roots }` for a `file_write` tool, `ProcessSpawn: { approval, egress? }` for a `spawn` tool. `approval` is `"none"` or `"required"`, `roots` is an array of absolute directories, and `egress` is an array of destinations written `host`, `host:port` or `host:*` (port 443 when omitted). `host` uses letters, digits, `.` and `-`, so an IPv6 literal is not accepted. An `egress` entry outside that form refuses the declaration. Omitting `egress`, or leaving it empty, leaves the spawned program's proxy with no destination to admit. A missing grant refuses the declaration, for example with `config.capabilities.ProcessSpawn.approval = <missing>`. With `tools: {}` no grant is needed. |
| `exclusive` | Bool | No — default `false` | Whether this actor waits for the results of its pending calls before it takes the next arrival. See State. |

A tool may also carry its own `approval` key (`"none"` or `"required"`). A call waits for
approval when either the tool's `approval` or the grant's `approval` is `"required"`. This
actor has no top-level `approval` key.

A `spawn` child runs inside an OS boundary. It starts in its pipeline's `workspace/`
(`<state>/pipelines/<ProjectId hex>/workspace/`) and may write there and under this actor's `FsWrite` roots. With no `FsWrite` grant, only
the working directory is writable. Daemon state (including its Unix sockets), host secret
paths and other nodes' folders are closed; the read restrictions use the harness boundary's
secret paths. The OS boundary blocks direct socket connections and closes Unix socket
connections. The child receives a local HTTP proxy in `HTTP_PROXY`, `HTTPS_PROXY`,
`http_proxy` and `https_proxy`. A connection that ignores the proxy is blocked by the OS
boundary and fails inside the program. Platforms without this OS boundary refuse the
spawn with `parameter_denied` and capability `process_spawn`, recorded as the tool's
result.

The proxy admits only the destinations in `ProcessSpawn.egress`, and without `egress` it
admits none. The proxy judges the first request head of each connection made to it. It
does not judge or examine the bytes the child sends after that head. On a plain HTTP
connection it reads the destination's response heads up to the first final head and
rewrites only that final head, as described below.

A `CONNECT host:port` request is judged only by that `host:port`, at any port an `egress`
entry admits. After the proxy answers `200`, it relays the tunnel's bytes in both
directions without reading them. The names inside TLS, and the `Host` of a plain HTTP
request sent through a tunnel, reach the destination as the child wrote them.

A plain HTTP request is judged by the authority in its request line, as in
`GET http://host:port/path`, at port 80 when the URL omits it. In that request head, the
proxy replaces any `Host` the child wrote with that authority, removes `Connection`,
`Proxy-Connection` and `Keep-Alive`, and adds `Connection: close`. It also removes those
three headers from the destination's final response head, including a `101` head, and adds
`Connection: close` there. Other `1xx` interim heads, such as `100` or `103`, pass
unchanged before the final head. A client that reads an interim head as its answer does not
see `Connection: close` on it. Such a client may write its next request on the same
connection. That request is relayed as described below, is not refused or listed in
`egress_denied`, and the client may read the rest of the first answer as the reply to it.
The proxy does not remove an `Upgrade` header. Because it replaces `Connection`, the
destination receives that header without the `upgrade` connection option, and whether it
switches protocols is the destination's decision. A `101` it sends is handled as above. A
`ws://` target written in a request line gets 400. A client that tunnels WebSocket through
`CONNECT` reaches the destination as described for tunnels. A response head over the
proxy's size limit (below) cannot be rewritten, so the proxy does not pass it on. The child
receives HTTP 502 instead, and the proxy then closes both connections without relaying
anything more. Bytes the child wrote after its request head may already have reached the
destination by then. This 502 is not listed as a refusal. A destination that closes before
ending its head has the bytes it sent passed on to the child.

After a rewritten final head, the proxy does not close the connection. It relays the rest
of the connection in both directions without examining it. A client that follows
`Connection: close` sends its next request on a new connection, which the proxy judges. A
client that writes another request on the same connection anyway has it relayed to the
declared destination as written, whether that destination closes after its response or
keeps the connection open. The destination decides whether to read and answer it. Bytes
after a `101` are relayed the same way. The proxy judges none of these.

The proxy answers a destination outside `egress` with HTTP 403. It answers a request it
cannot judge with HTTP 400. That is a request with no target, a target that is neither a
`CONNECT` authority nor a URL starting with lowercase `http://` (so `HTTP://…` and
`https://…` targets get 400), an authority with an empty host (as in `http:///path` or
`CONNECT :443`), or a port that does not parse. It answers a request head over its size
limit with HTTP 431. The size limit is 16 KiB, counted through the blank line that ends a
head, and it applies to request and response heads alike. A declared destination it cannot
connect to gets HTTP 502 and is not listed as a refusal.

When the call succeeds, the result's `egress_denied` lists the 403, 400 and 431 refusals,
each under its `at` with a count. `at` is the destination's `host:port` when the request
line names one. Otherwise it is the request target as written, or the whole request line
when there is no target. When the call fails after the program started, the result is Err and
its body has no `value`. A program stopped by `process.deadline_secs` fails with
`transport_terminal`. The refusals are kept
in the journal with that call's recorded failure as `boundary_denied` entries; they
are not copied into the result envelope or the approval request on the canvas.

The published schema types `tools` as an open object. The registration checks each
tool's `approval` at commit when `tools` is literal, including when another field is a
reference. If a reference supplies `tools`, the registration checks its approvals at
activation. The same decoder checks a literal declaration's templates before commit
and reads the templates at activation.

| `effect` | Other keys |
| --- | --- |
| `"file_read"` | `path` |
| `"file_write"` | `path`, `mode` (`"create"` or `"replace"`) |
| `"spawn"` | `program`, `arguments` (array of strings) |
| All three effects | `approval` (optional: `"none"` or `"required"`) |

In a literal declaration, a key outside the selected effect's row and the common row is
refused before commit with `ConfigRejected` at `config.tools`. When the template decoder
refuses such a key at activation, the failure detail code is `tool_executor.invalid_template`.
For literal `tools`, an invalid `approval` is refused at `config.tools.<name>.approval`
with `ConfigRejected`. The diagnostic lists the allowed values. If a reference supplies the invalid policy on first activation,
the failure detail is `{code: "activation.config_admission", slot: "tools"}`.
A duplicate tool name, an unknown effect tag, a partial template, or a template that does
not produce exactly one effect for a call is also refused.

## State

Each call that produced a concrete effect is kept, with the tag of that effect, until that
effect's outcome arrives.

With `exclusive` false (the default), this actor does not hold a call back for another
call's result or approval: each call produces its own effect when it arrives. Each result
leaves on `result` with its own call `id` when that effect settles, so results can leave in
a different order than the calls arrived. A tool that requires approval asks once per call.
A `spawn` effect uses the daemon's `[process]` slots: while `max_concurrent` children are
running it waits for a slot, and when `queue_capacity` is set and that many requests are
already waiting, the call receives `result` Err.

With `exclusive` true, the inlet closes while any call is pending: the next call waits at
the destination inlet and is taken after the pending calls' results have left, including
while a pending call waits for approval. Calls from multiple producers use that inlet's
capacity and delivery policy. The calls that one arrival carries, for example from a
`flatten`, are taken together.

A concrete effect that fails emits Err on `result` with the effect failure reason.
A malformed call with a readable `id` receives Err with `input_out_of_domain`, and a tool
outside the allowlist receives Err with `domain_rejected`. A call denied by an authority
check receives Err with the `parameter_denied` effect failure. A success outcome whose
kind does not match that call's effect closes that call with Err and `input_out_of_domain`.

The actor records an input without a readable `id` as a rejected input with reason `input_out_of_domain`. The actor records an outcome with no pending call as a rejected input with reason `outcome_unclaimed`.

## Rejections

| Code / name | When |
| --- | --- |
| `ConfigRejected` | Duplicate tool name, forbidden effect constructor, partial template, unknown template key, invalid tool approval, an `exclusive` that is not a Bool, or a configuration that cannot turn one call into exactly one effect. |
| `input_out_of_domain` | A malformed call with a readable `id` receives an Err on `result`. Otherwise the actor records the call as a rejected input. No external effect is produced. |
| `domain_rejected` | A tool outside the allowlist receives `result` Err. |
| Effect failure, including `parameter_denied` | An authority check denies the call, or its concrete effect fails. `result` emits Err with the effect failure reason. |
| `input_out_of_domain` | A success outcome whose kind does not match that call's effect closes that call with `result` Err. |
| `outcome_unclaimed` | The actor records an outcome with no pending call as a rejected input. |

## Example

This is a change for a pipeline that already has an agent named `worker`. Read that name
from the session’s `current.ts`; a bound CLI agent runs its own tools, so use this wiring
only with a harness that emits tool requests to Circular. Replace the file and program
paths with paths available on your machine.

```ts
import { worker } from "circular:current";
import { toolExecutor } from "@circular/core";

export const tools = toolExecutor({
  tools: {
    read_log: { effect: "file_read", path: "/var/log/app.log" },
    remediate: { effect: "spawn", program: "/usr/local/bin/remediate", arguments: [], approval: "required" },
  },
  capabilities: {
    FsRead: { approval: "none", roots: ["/var/log"] },
    ProcessSpawn: { approval: "none" },
  },
});

worker.out.tool_request.into(tools.in.call);
tools.out.result.into(worker.in.tool_result);
```

Here `worker` is the existing `agent`. The declared `program` runs inside the OS process
boundary without needing any allowlist entry in `config.toml`.
