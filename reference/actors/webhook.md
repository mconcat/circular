# webhook

A source boundary that listens for HTTP `POST` requests on a loopback socket address and
emits each accepted request body on `event`.

## Ports

| Direction | Name | Payload | Required |
| --- | --- | --- | --- |
| Outlet | `event` **(primary)** | Closed object `{ body: String }` | — |

There are **no inlets** and there are no dynamic ports.

Each accepted `POST` request body is validated as UTF-8 text and emitted as `{ body }`. To
decode JSON payloads on a wire, chain `.parse({ decoder: "json", field: "body" })` on the
outlet.

## Configuration

| Key | Type | Required | Meaning |
| --- | --- | --- | --- |
| `listen` | String | **Yes — no default** | Numeric loopback socket address and port, such as `"127.0.0.1:32180"` or `"[::1]:32180"`, with a port from 1 to 65535. |
| `path` | String | No — default `"/"` | Route path beginning with `/`, with no whitespace, query string or fragment, such as `"/incidents"`. Only `POST <path>` is accepted; other paths receive `404`. |
| `bearer_secret` | String | No — omitted by default | Secret file name under `<state>/secrets/<name>` (regular file owned by the daemon user with mode `0600` in a `0700` directory). When omitted, loopback requests require no `Authorization` header. When set, every request must carry `Authorization: Bearer <secret>` matching the current file contents. |

`webhook` takes no `capabilities` slot in its config. When an agent creates or edits a
`webhook`, the edit waits for **Added access** approval showing the `listen` address for
`NetworkListen`.

A hostname such as `localhost`, a wildcard or non-loopback address, and port `0` are
refused before the change commits. Editing `listen`, `path` or `bearer_secret` replaces
that actor's listener in place without restarting the daemon or interrupting other actors.

When a request includes a non-empty `Idempotency-Key` header, the pipeline deduplicates
repeated submissions carrying the same key on that actor's stream.

### Header and body limits

Request headers may not exceed **16 KiB (16,384 bytes)** (`431`), and the request body may
not exceed **1 MiB (1,048,576 bytes)** (`413`).

## State

Stateless in the actor's own turn loop. The listener runs alongside the standing actor,
closes when the actor retires, and answers `503` with `Retry-After` while the pipeline or
actor is paused.

## Rejections

| Code / name | When |
| --- | --- |
| `ConfigRejected` | `listen` is missing or not a numeric loopback address with a non-zero port; `path` does not start with `/` or contains a query, fragment or whitespace; `bearer_secret` is empty or contains path separators; or an unknown key is present. |
| `activation_failed` (`source.listen_rejected`) | Binding `listen` failed (for example, the port is already in use). Only this actor fails; the pipeline and other actors remain standing. |

HTTP responses handled at the listener without emitting on `event`:

| Response | Cause |
| --- | --- |
| `202` | Request accepted and recorded (or deduplicated by `Idempotency-Key`). |
| `400` | Malformed HTTP/1.1 request line or headers, duplicate headers, invalid `Content-Length`, or invalid UTF-8 body. |
| `401` | Missing or non-matching `Authorization: Bearer` header when `bearer_secret` is configured and `<state>/secrets/<bearer_secret>` is readable. |
| `404` / `405` | Request path does not match `path` / HTTP method is not `POST`. |
| `408` | Complete request headers and body did not arrive within the 30-second request deadline. |
| `411` | Missing `Content-Length` header. |
| `413` | Request body exceeds 1 MiB. |
| `415` | Request includes `Transfer-Encoding` or `Content-Encoding`. |
| `431` | Request headers exceed 16 KiB. |
| `500` | Submission was rejected at the source boundary. |
| `503` | Pipeline or actor is paused, downstream lossless capacity or listener concurrency is full, or `<state>/secrets/<bearer_secret>` is missing or unreadable (includes `Retry-After`). |

## Example

```ts
import { webhook, tap } from "@circular/core";

export const alerts = webhook({
  listen: "127.0.0.1:32180",
  path: "/incidents",
});

export const decoded = alerts.parse({ decoder: "json", field: "body" }).tap();
```
