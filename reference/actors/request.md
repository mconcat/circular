# request

The actor uses its configuration to build an HTTP request for each incoming event. The actor does not batch events, interpolate URLs, follow redirects or stream responses. A redirect appears in the response status.

A **transient** failure is retried by the effect executor, not by this actor. There are two
kinds. Either the request never reached the server — the host name did not resolve, or the
connection was refused or timed out before it was established — or the server answered `429`
or `503`, saying it did not process the request. The same request is sent again after the
waits in `retry_delays` (by default 1 s three times, then 5 s three times, then 15 s three
times); a longer `Retry-After` from the server is followed instead. The actor sees only the
last settlement: the response that finally came back, or `retry_exhausted` with the number of
attempts. For other outcomes, the first attempt settles the request. Any other status — `2xx`, `3xx`,
`4xx` other than `429`, and `5xx` other than `503` such as `500`, `502` and `504` — is a fact
on `response`. A connection that drops or times out after the request was sent fails with
`transport_terminal`. Those two may already have changed something on the server, so sending
the request again could do it twice. While a retry is waiting the request is still pending;
Pause and Force Pause cancel a waiting retry, and a daemon that stops keeps it pending for
its next start.

## Ports

| Direction | Name | Payload | Required |
| --- | --- | --- | --- |
| Inlet | `event` **(primary)** | Any value. With `method: "post"` it must be `Bytes` or `String` and becomes the body; with `"get"` it is not read at all | Yes |
| Outlet | `response` **(primary)** | Closed object `{ status: UInt, body: Bytes, truncated: Bool, retry_after_seconds: UInt \| Null }` | — |

Configuration does not expand the port set: method, URL and headers are configuration, not
ports.

Downstream actors can inspect HTTP status codes, including 4xx, in `status`. A
`429` or `503` reaches `response` only when retries are off (`retry_delays: []`); otherwise it
is retried as above. Other `5xx` statuses such as `500`, `502` and `504` reach `response` at
once. With retries off, a request that never reached the server fails with
`transport_unreached`. `retry_after_seconds` carries delta-seconds only; an HTTP-date is not reinterpreted
and comes through as null. `truncated` says the response body hit the snapshot bound.

## Configuration

| Key | Type | Required | Meaning |
| --- | --- | --- | --- |
| `method` | `"get"` \| `"post"` | **Yes — no default** | The HTTP method. Lowercase only: exactly `"get"` or `"post"`. `"GET"` and `"POST"` are **not** normalised; the change that declares them is refused before it commits. |
| `url` | String | **Yes — no default** | The request URL. |
| `headers` | Array | No — default `[]` | Each entry is either `{ name, value }` for a literal header or `{ name, secret }` naming a secret held outside the graph. `name` is required, and exactly one of `value` or `secret`. Header names must be lowercase HTTP tokens. Literal header values cannot contain a carriage return or line feed. |
| `retry_delays` | Array of whole milliseconds (`bigint`), each at least 1 | No — if omitted, uses `[effects] retry_delays` from the daemon's `config.toml` | Time in milliseconds before each retry after a transient failure. The length of the array is the number of retries; `[]` never retries. |
| `capabilities` | `{ HttpFetch: { approval, hosts? } }` | **Yes — no default** | Permission for HTTP requests. `capabilities.HttpFetch.approval` is `"none"` or `"required"` and must be written. Optional `capabilities.HttpFetch.hosts` is a non-empty array of `host`, `host:port` or `host:*` entries bounding dynamic `ref(...)` URLs (or scoping a literal `url`). Without `capabilities` the declaration is refused with `config.capabilities = <missing>`, and without `approval` with `config.capabilities.HttpFetch.approval = <missing>`. |

A request waits for approval when `capabilities.HttpFetch.approval` is `"required"`. There is no
top-level `approval` key; a declaration that writes one is refused.

A secret header stores its reference name in configuration; the effect resolves its
value from `<state>/secrets/<name>` before sending the request.

Allowed hosts come from the actor's own declaration — no `[http]` table in `config.toml` is
needed. When `url` is a literal string and `capabilities.HttpFetch.hosts` is omitted, the
actor authorizes the authority (`host` or `host:port`) written in `url`. When
`capabilities.HttpFetch.hosts` is supplied, its entries take three forms: `host`, `host:port`
or `host:*`. If both a literal `url` and `capabilities.HttpFetch.hosts` are supplied, the
literal `url`'s authority must be allowed by `hosts` or the declaration is refused before it
commits. When `url` is bound to an outlet via `ref(...)`, supply `capabilities.HttpFetch.hosts`
to bound the authorities that reference updates can contact.

After trimming whitespace around an entry, matching is case-sensitive against the URL's
authority: the host and any explicitly written port. `"api.example.com"` matches
`https://api.example.com/path` but not `https://api.example.com:443/path`.
`"127.0.0.1:9090"` matches that exact host and port, not `localhost:9090` or a URL with
no written port. `"host:*"` matches that exact host with any port or no written port;
host wildcards such as `"*.example.com"` and `"*"` are rejected. IPv6 addresses use
brackets, as in `"[::1]:*"`.

Entries containing a scheme or path, empty strings, duplicates, non-strings, an empty `hosts`
array, or invalid ports (empty, nonnumeric or above 65535) are rejected before commit. Plain
`http://` is sent only to loopback hosts (`localhost`, `127.0.0.1`, `[::1]`); other hosts
require `https://`.

A dynamic `url` outside `capabilities.HttpFetch.hosts`, or a plain `http://` request to a
non-loopback host, fails with `parameter_denied` before anything is sent. The same code also
covers a secret header the vault cannot supply, and a response whose body contains a value from
`<state>/secrets/` — that one is refused after the request was sent, before the response is
recorded. When `response` receives a `parameter_denied` Err, at least one of these does not
hold: the actor's declared HTTP host grant allows the URL's authority; a plain `http://` URL
names a loopback host; each secret header's name is in `<state>/secrets/` and its value is
UTF-8 text with no ASCII control character other than tab; the response body contains no value
from the secret vault (checked after the request was sent).

## State

One number: how many requests have been submitted and not yet settled. Requests can run concurrently and finish in a different order from the one in which they were submitted. Nothing carries over between
requests, and this count is not checkpointed — recovering an in-flight request belongs to
the settlement path, not to the actor.

## Rejections

| Code / name | When |
| --- | --- |
| `ConfigRejected` at `config.method` | `method` is anything other than `"get"` or `"post"`. The change is refused before it commits, and nothing starts. The diagnostic reads `config field config.method has a value that is not allowed; allowed: "get", "post"`. |
| `ConfigRejected` at `config.url`, `config.headers` or `config.capabilities.HttpFetch.hosts` | `url` is not a valid URL with a supported scheme, or is outside `capabilities.HttpFetch.hosts` when both are supplied; `hosts` is empty, contains duplicates, wildcards, schemes, paths or invalid ports; a header entry is not exactly one of `{ name, value }` and `{ name, secret }`, or carries another key; a header name that is not a lowercase HTTP token, a value with a line break, or an empty secret name. The change is refused before it commits. |
| `input_out_of_domain` | A `post` whose payload is neither `Bytes` nor `String`. A structured value is answered with an Err rather than stringified into a body. |
| `input_out_of_domain` | An arrival on an unknown inlet. The actor records the arrival as a rejected input. |
| Transport failure | The request settled as a failure. The failure kind is carried through unchanged — a transport failure is not folded into a domain rejection. |
| `retry_exhausted` | A transient failure outlasted `retry_delays`. The recorded failure body has `value.tag` UInt(8) and `value.detail` UInt holding the number of attempts, including the first. |
| `parameter_denied` | A dynamic URL's host is outside `capabilities.HttpFetch.hosts`; a plain `http://` URL names a host that is not loopback; a secret header cannot be resolved from `<state>/secrets/`; or the response body contains a value from the secret vault (refused after the request was sent). All four pass activation. The actor answers a host outside the grant, a plain `http://` URL to another host and a secret header name missing from the vault before it submits the request. A secret value that cannot be sent and a response that carries a vault value fail at settlement. |

Every failure of an accepted `event` answers on `response` as an Err carrying the failure's
code. A `post` payload that cannot become a body, and a denied `post`, carry the received
payload as the body. A denied `get` and every failed settlement carry null as the body. The actor records an arrival on an unknown inlet as a rejected input.

This actor has no idempotency identifier and rejects durable inputs.

## Example

```ts
import { timer } from "@circular/core";

export const everyMinute = timer({ every: 60000n });
export const probe = everyMinute.out.tick.request({
  method: "get", // lowercase only: "get" or "post"
  url: "http://127.0.0.1:9090/api/v1/query?query=up",
  capabilities: { HttpFetch: { approval: "none" } },
});

export const responses = probe.out.response;
```

`body` is Bytes. A `json` parse reads it directly when it holds UTF-8 text:
`probe.out.response.parse({ decoder: "json", field: "body" })`. `kv` and `regex` read only a
String field, so map the body through `string(event.body)` first.
[Wire preprocessing](../combinators.md) describes both steps.
