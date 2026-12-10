# Wire preprocessing: map, filter, bang, parse, flatten, encode

`map`, `filter`, `bang`, `parse`, `flatten` and `encode` are chain methods on an outlet or a handle.
They are **not actors**. Each one adds a step to the receiving inlet of the wire it is
written on, so the steps belong to the destination actor. They do not appear as nodes,
they hold no state, and no value sits between two of them.

```ts
import { input } from "@circular/core";

export let events = input({ label: "events" });
export let failures = events.filter("event.level == 'error'").tap();
events.mount("events", "request");
failures.mount("failures", "result");
```

Here the filter runs on the inlet of `failures`. Another wire from `events` with a
different filter is a different branch, and neither branch sees the other's steps.

On the default canvas, click a wire to pin its controls. **+** adds a step after you choose its kind and press **Apply**. Click an existing step to edit it and press **Apply** to submit. Option-click a step to remove it, or drag it toward a neighbor and release to move it one place.

Steps on one wire run in the order they are written. A step that fails stops the rest of
that wire's steps for that value.

## The name of the arriving value

Inside a `map` or `filter` string the arriving value is named **`event`**. That is the only
declared name, whatever the destination inlet is called: a map on the wire into a `notify`
actor's `notification` inlet still reads `event`, not `notification`. Any other name is
refused when the program is admitted:

```text
ConfigRejected: actor `failures`; preprocess[0].config.predicate = "value.level == 'error'"; predicate was rejected: …
```

Map and filter accept literal CEL strings or supported single-expression arrow functions.
The authoring prepass lowers those functions to CEL and rejects unsupported callback syntax.

## Functions inside an expression

Expressions can call only supported functions. If you call another function, admission rejects the program and lists the functions it accepts.

```text
ConfigRejected: actor `joined`; preprocess[0].config.transform = "['a', 'b'].join(',')"; transform was rejected: `join` is unavailable. Available functions: …
```

Numbers that arrive as text are read with `double(...)`, `int(...)` or `uint(...)`. The
Prometheus HTTP API is one such source: every sample value is a string, as in
`"value": [1727000000.5, "0.16"]`. `double(r.value[1]) > 0.05` compares that sample as a
number. Text that does not read as a number is an evaluation error. It is not read as `0`.

Comparisons between `int`, `uint` and `double` preserve integer precision.
For example, `9007199254740993 > 9007199254740992.0` is `true`.
`NaN` is a floating-point value with no order. If either number is `NaN`, `==` returns
`false` and `!=` returns `true`. In that case, `<`, `<=`, `>` and `>=` are evaluation errors.
Admission rejects comparisons between different known base kinds unless both are numeric.
This check skips arrays, objects and comparisons inside comprehensions. An incompatible
comparison can still fail when evaluated.
A Prometheus `0/0` ratio arrives as the text
`"NaN"`. Test for it before comparing:
`r.value[1] != 'NaN' && double(r.value[1]) > 0.05`.

## The six steps

| Step | Config | What reaches the actor |
| --- | --- | --- |
| `map(transform)` | A CEL string or supported single-expression arrow function | The value of the expression. It replaces the arriving value. |
| `filter(predicate)` | A CEL string or supported single-expression arrow function | The arriving value unchanged when the predicate is `true`; nothing when it is `false`. |
| `bang()` | None | `null`. The step discards the payload but still passes on the arrival. |
| `parse({ decoder, field?, arguments? })` | `decoder` is `"json"`, `"kv"` or `"regex"`. Optional `field` names the text field to read on an arriving object; when omitted, the step reads the arriving String payload directly (or UTF-8 Bytes for `"json"`). | With `field`, the arriving object with `field` removed and the decoded fields merged in at the top level (a decoded field with the same name wins). Without `field`, `"json"` emits the decoded JSON value (object, array, or primitive), and `"kv"` / `"regex"` emit an object of extracted fields. |
| `flatten({ at })` | `at` is a payload path to an array (`[]` for a root array) | One value per array element: the arriving value with the array at `at` replaced by that element (objects, primitives, or nested arrays). An empty array produces nothing. |
| `encode({ encoder, field? })` | `encoder` is `"json"`; optional `field` selects one object member | Compact JSON String for the whole value, or for that member with other members unchanged. |

### map

```ts
export let doubled = source.map("{'doubled': event.a * 2, 'kept': event}").tap();
```

`{ a: 21n }` arrives at `doubled` as `{ doubled: 42n, kept: { a: 21n } }`.
With the JavaScript number `21`, `event.a * 2` tries to multiply a `double` by an `int`.
The rejected input record gives `evaluation.unsupported_binary_operator` as the error code for that step.
The result of a map
is whatever the expression builds; nothing of the old value survives unless the expression
includes it.

### filter

The predicate must produce a Bool. `false` drops the value on that wire. A non-Bool result
or an evaluation error is a failure, not a `false` (see "When a step fails").

### bang

`bang()` turns any arrival into `null`. Use it to count or trigger on arrivals whose content
does not matter.

### parse

`field` optionally names a **String** field of the arriving object, or UTF-8 **Bytes** for `json`. When `field` is omitted, `parse` reads the arriving payload directly (`String`, or UTF-8 `Bytes` for `json`) — for `"json"` without `field`, top-level arrays and primitives are emitted directly as well as objects.
The three decoders read it as follows.

| `decoder` | `arguments` | Decoded fields |
| --- | --- | --- |
| `"json"` | none | The members of a JSON object. Integer literals in the signed 64-bit range become Int, except for `-0`. The decoder reads `-0`, numbers written with a decimal point or an exponent, and integers outside that range as Float. Out-of-range integers may round to the nearest binary64 value. A top-level array, number or string is a failure, because there are no fields to merge. |
| `"kv"` | `{ pair_separator, value_separator }`, both non-empty strings | One String field per `key<value_separator>value` piece. Pieces without the value separator are skipped. |
| `"regex"` | `{ pattern }`, a non-empty RE2 pattern | One String field per named capture group that took part in the match. Unnamed groups produce nothing. No match is a failure. |

The registered output type for `kv` and `regex` is an open object. At runtime the fields each decoder extracts contain strings.

| Arriving value | Step | Value that reaches the actor |
| --- | --- | --- |
| `{ status: 200, body: "{\"status\":\"success\",\"data\":{\"x\":1}}", other: "kept" }` | `parse({ decoder: "json", field: "body" })` | `{ status: "success", data: { x: 1 }, other: "kept" }` |
| `{ line: "a=1;b=two;junk" }` | `parse({ decoder: "kv", field: "line", arguments: { pair_separator: ";", value_separator: "=" } })` | `{ a: "1", b: "two" }` |
| `{ line: "GET /api/products 200" }` | `parse({ decoder: "regex", field: "line", arguments: { pattern: "^(?P<method>[A-Z]+) (?P<path>[^ ]+)" } })` | `{ method: "GET", path: "/api/products" }` |

In the first row the decoded `status` replaced the HTTP status, and a predicate downstream
reads `event.data`, not `event.body.data`.

**Bytes bodies.** `json` reads a String field, or a Bytes field holding UTF-8 text; invalid
UTF-8 fails the step. `kv` and `regex` read only a String field. A `request` response body
is Bytes, while a webhook body arrives as a UTF-8 String. JSON parse reads either directly;
`kv` and `regex` need `map("{'body': string(event.body)}")` first for a Bytes body.
A file’s `content` outlet emits the bytes themselves. For UTF-8 JSON bytes or raw JSON lines, `parse({ decoder: "json" })` reads the payload directly without wrapping it in an object.

```ts
export let parsed = probe.out.response
  .parse({ decoder: "json", field: "body" })
  .tap();
```

### flatten

`at` is a payload path: string elements select object keys and non-negative integer
elements select array indices (`[]` selects a root array). Elements may be objects, primitives, or nested arrays.

```ts
export let perItem = source.flatten({ at: ["items"] }).tap();
```

`{ svc: "cart", items: [{ n: 1 }, { n: 2 }] }` arrives at `perItem` as two values,
`{ svc: "cart", items: { n: 1 } }` and `{ svc: "cart", items: { n: 2 } }`. With `at: []`, `["a", "b"]` arrives as `"a"` followed by `"b"`.

### encode

`encode({ encoder: "json" })` turns the whole arriving value into a compact JSON String.
With `field`, the arrival must be an object containing that member. Only that member is
encoded. Other members remain unchanged. An explicit `field: ""` selects the member
whose name is the empty string. A missing member or a non-object arrival fails.

Null, Bool, Int, finite Float, String, Array and Object are accepted, recursively. UInt,
Bytes and non-finite Float fail. Object members keep the Value's key order, and non-ASCII
text remains UTF-8. Int and Float retain their number kinds, including `1` and `1.0`.

```ts
export let call = source.encode({ encoder: "json", field: "arguments" }).toolExecutor(config);
```

`{ arguments: { n: 1 }, name: "lookup" }` reaches the actor as
`{ arguments: "{\"n\":1}", name: "lookup" }`.

## When a step fails

A `map` or `filter` expression can fail to evaluate, and a filter must return a Bool.
`parse` fails if its field is missing or the decoder cannot read the input. All three decoders accept
a String, and the JSON decoder also accepts UTF-8 Bytes. A regex must
match, and a `flatten` path must select an array. `encode` fails if its selected field
is missing or the value cannot be encoded as JSON.

A failed value is not dropped silently. The inlet that receives it decides where it goes.

If the receiving inlet does not accept Err results, it records the failed value as a **rejected input**. The value does not reach the actor. The `dead.letters` query lists it with reason code
`processing`, and its `detail` names the processing cause and the failure point: the wire,
the step's `index` in that wire, and its `kind` (`"map"`, `"filter"`, `"parse"`,
`"flatten"`, `"encode"`). A cause of `input_out_of_domain` means the value was outside the domain of that step.

When the receiving inlet accepts Err results, the failure produces no rejected input record. Examples include the `event` inlet of a [`match`](actors/match.md) actor and the `tool_result` inlet of an [`agent`](actors/agent.md). The arrival as recorded
before this inlet’s preprocessing reaches the actor as an Err result. `match` emits
`{ code, detail, body }` on `err`, where `body` is that arrival, and a value that passed
every step leaves on `ok`. Wire through `match` when a failure should become data your
pipeline acts on.

## Observing a step's output

`arrival.scan` takes the name of a root mount and reads recorded arrivals **before** inlet
preprocessing, so a value that a filter drops or a parse rejects still appears there.
The row's `actor`, `index`, `observed_at_ms`, `at` and `causal_parents` locate the recorded
arrival. `result` is that arrival's envelope result, read with `envelopeResultReason`,
and is not a verdict on these preprocessing steps.
The row includes `port`, `edge` and `occasion` when recorded.
The scan keeps its export `role`, origin `kind` and external-origin bytes or null in `origin`.
A readable row includes `body` and any recorded `approval` or `ticket`.
If the daemon cannot read an arrival's body, the row carries `body_unreadable: {code, slot}`.
The row omits `body`, `approval` and `ticket`.
To see what the steps produced, put a `tap` after the actor that carries them and read that tap:

```ts
export let parsed = raw.parse({ decoder: "json", field: "body" }).tap();
export let parsedOut = parsed.tap();
parsedOut.mount("parsed", "result");
```

## How long a wire waits

A wire holds each delivery for its `delay`, in rational seconds, before the destination
receives it. A wire with no declared delay waits 200 milliseconds (`{ num: 1n, den: 5n }`). The canvas shows the value moving along the wire during that time. To deliver without waiting, set the delay to zero, for example `src.into(sink, { delay: { num: 0n, den: 1n } })`. A pipeline that
has just gone quiet may still have values on its wires.

The receiving inlet applies the wire’s capacity and delivery policy. With room available, `Durable` records the delivery and `Lossless` and `BestEffort` queue it. At capacity, `Lossless` and `Durable` hold the delivery. `BestEffort` drops the incoming value with `DropNewest`, or makes room by dropping the oldest queued values with `DropOldest`. The producer offers each emission to each destination. While a reliable delivery is held for capacity, the producer cannot consume its next input, so later emissions to its other destinations can also be delayed.
