# file

Reads and writes one file on disk (`mode: "rw"`, the default), or subscribes to lines appended to files matching a path/glob (`mode: "tail"`).

## Ports

When `mode` is `"rw"` (default):

| Direction | Name | Payload | Required |
| --- | --- | --- | --- |
| Inlet | `write` **(primary)** | `Bytes` or `String`, submitted as a whole-file replacement | No — optional |
| Inlet | `read` **(injectable)** | Any value; the content is not read — it is a pulse | No — optional |
| Outlet | `content` **(primary)** | `Bytes`: what was read, undecoded | — |

When `mode` is `"tail"`:

| Direction | Name | Payload | Required |
| --- | --- | --- | --- |
| Inlet | `control` **(primary, injectable)** | `{ op: "replay_from_start" }` control pulse | No — optional |
| Outlet | `line` **(primary)** | `{ path: String, offset: Int, body: String }` | — |

## Configuration

| Key | Type | Required | Meaning |
| --- | --- | --- | --- |
| `mode` | `"rw" \| "tail"` | No — default `"rw"` | `"rw"` treats `path` as a whole-file read/write handle; `"tail"` tails lines appended to `path` (supports `*` and `**` globs). |
| `path` | String | **Yes — no default** | Absolute file path (`"rw"`) or absolute file/glob pattern (`"tail"`). |
| `poll` | Int (`NonZeroMilliseconds`) | Optional when `mode: "tail"` (default `1000n`); forbidden in `"rw"` | Poll interval in milliseconds for `"tail"` mode. |
| `capabilities` | `{ FsRead: { approval, roots }, FsWrite?: { approval, roots } }` | **Yes — no default** | `FsRead` is required in both modes; `FsWrite` is also required when `mode` is `"rw"`. |

`path` must be absolute. Activation normalises `..` segments and refuses a path that
escapes the filesystem root; the grant’s `roots` are checked when a read or write runs. A
relative path, or one that escapes the root, passes the create-input schema but is refused
before the change commits, with `ConfigRejected` at `config.path`. A path outside `roots` is
accepted at activation. The actor checks the grant for each `read` or `write` before submitting an effect. If the path is outside the grant, a `read` emits a `parameter_denied` Err on `content`. For a `write`, the actor records the input as rejected with reason `parameter_denied`. Neither submits an effect. A path under `roots` that resolves outside them through a
symbolic link fails at settlement with `parameter_denied`. A read or write waits for approval
when the matching grant's `approval` is `"required"`. There is no top-level `approval` key; a
declaration that writes one is refused.

Changing `path` switches the actor to a different file and starts a new incarnation.

A replacing write opens the file with create-and-truncate: **a file that does not exist is
created by the write itself**, and an existing file is replaced with no old tail left behind.
There is no separate create step, existence check or retry. Parent directories are not created for you, and a write can leave a partially replaced file.

## State

Either idle, or pending one read or one write. Waiting wired inputs are held at the
destination inlet.

This actor is **single-flight**. While one effect is pending, wired inputs wait at the
inlet. The inlet releases them after the actor consumes the previous effect's outcome.
A read already waiting behind a write runs after that write settles. A read sent on a separate wire can reach the actor first. Write completion is recorded in the journal and emits nothing on `content`. Other processes can change the file between operations.

Waiting wired inputs are subject to inlet capacity and delivery policy. The actor has no
internal input queue. Restart reconstructs its execution state by replaying its recorded
arrival column. If the actor's cached checkpoint matches the recorded arrivals, replay resumes where the checkpoint left off. Otherwise it starts with the first arrival. The file's contents remain on disk.

## Rejections

| Code / name | When |
| --- | --- |
| `ConfigRejected` | `path` is missing or does not satisfy the schema. |
| `input_out_of_domain` | A `write` payload that is neither `Bytes` nor `String`. The actor records the payload as a rejected input. The current pending effect is untouched. |
| Unknown inlet | An arrival on an inlet this actor does not have. The current pending effect is untouched. |
| `parameter_denied` before the effect | The path is not under the matching grant's `roots` when the input is processed. A read emits a `parameter_denied` Err on `content`. For a write, the actor records the input as rejected with reason `parameter_denied`. No effect is submitted. |
| Terminal failure | The file to read is missing, the write failed, or the path resolves outside `roots` through a symbolic link (`parameter_denied`). A read answers on `content` with an Err carrying the failure's code; a write's settlement records the failure. The failure kind is preserved. |
| Outcome kind mismatch | A settlement whose kind does not match the effect that was submitted. A read emits an `input_out_of_domain` Err on `content`. For a write, the actor records a rejected input with reason `input_out_of_domain`. |

The actor records the original input as rejected for invalid write payloads, writes outside the grant's `roots`, and arrivals on an unknown inlet. A failed read, including
a read whose path is outside its grant's `roots`, answers on `content` as an Err carrying the
failure's code; its body is null, because `read` does not read its input. Write settlements
emit nothing. A successful write is recorded
with `body.ok: true`, `body.kind: "written_length"` and the byte count in `body.value` as
UInt (`CircularUInt` in the SDK). The settlement's `occasion` identifies its causing arrival;
the settlement and input have separate record positions.
A readable settlement for a failed write carries the full failure body.
Consuming a failed effect outcome also lets the inlet release waiting inputs.

Watching a file for changes, appending, a set of encoders, and checkpointing file contents
are all outside this actor's scope.

## Example

Replace `/path/to/reports` with an existing absolute directory you want this actor to
read and write. Use the same directory in `path` and both grants’ `roots`.

```ts
import { file, text } from "@circular/core";

export const report = text({ emit_on_start: true, text: '{"status":"ready"}' });
export const scratch = file({
  path: "/path/to/reports/last-report.json",
  capabilities: {
    FsRead: { approval: "none", roots: ["/path/to/reports"] },
    FsWrite: { approval: "none", roots: ["/path/to/reports"] },
  },
});

report.into(scratch.in.write);
scratch.in.read.mount("read-report", "request");
export const contents = scratch.out.content
  .map("{'body': event}")
  .parse({ decoder: "json", field: "body" })
  .tap();
```

After the write settles, send a pulse to `read-report` to read the file. `content` emits the file as raw Bytes. The map puts them in `body`, the object field that `parse` reads. For the report above, `contents` emits `{ status: "ready" }`.

Write the paths as string literals in each config field. A shared constant, string interpolation or concatenation produces `authoring.prepass.config-not-literal`.
