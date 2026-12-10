# `@circular/protocol`

This package provides runtime functions and TypeScript types for Circular RPC. The package exposes envelopes,
address-domain-parametric declaration commands, query pages, subscription frames, session negotiation,
interaction payloads, replay messages, and transport/codec ports.

The package does not expose a pipeline snapshot as a graph. Current authored state is represented only
as a compacted, reconstructive list of the same `DeclarationCommand` union used by mutation and accepted
history.

Small runtime constructors cover result values, descriptors, envelopes, and a zero-copy in-process codec.
The package has no JSON wire codec. `@circular/client`'s `establish(transport, options)` builds
`wireEnvelopeCodec` from the caller's value ceilings and takes no codec.

`valueKey(value): string` returns the canonical Value codec bytes as lowercase hexadecimal for
Map keys, and `sameValue(a, b): boolean` compares those same bytes. Both are root exports of
`@circular/protocol`; NaN and null, -0 and 0, and `1n` and `{integer:"1"}` are distinct.
`valueKey` throws for values the codec cannot encode. `sameValue` preserves the SDK's absence
rule (`undefined` equals only `undefined`); other unencodable values compare false.

A derived boundary port ID includes the first 13 bytes of a SHA-256 digest as lowercase hex. `ReplayRewindRequest` takes `pace` and an optional `to` coordinate. Omitting `to` changes the pace at the current position.

## Integers are 64-bit, and JavaScript cannot hold all of them in a `number`

The value model has a signed 64-bit integer kind, `Int`. This package carries it as a
JavaScript `bigint`. The unsigned 64-bit kind, `UInt`, is carried by `CircularUInt`. A
JavaScript `number` is encoded as a `Float`, even when its value is a whole number.

A JavaScript `number` can represent every integer up to `Number.MAX_SAFE_INTEGER` (9007199254740991, about 2⁵³). The maximum `i64` value is 9223372036854775807. Converting an integer above `Number.MAX_SAFE_INTEGER` to a `number` can silently round it.

```js
Number(9007199254740993n)   // 9007199254740992   — off by one, no error
Number(2n ** 63n - 1n)      // prints 9223372036854776000
9007199254740993            // 9007199254740992   — the source literal already lost it
```

The second result is exactly 9223372036854775808, one above the original integer. JavaScript prints that `number` as `9223372036854776000`. In the third example, the numeric literal is already rounded before the codec sees it.

An arrival’s `observed_at_ms` is a millisecond reading on the recorded timeline. `daemon.health` provides `wall_clocks` pairs for relating those readings to wall time. For replay, `timeline.at` returns a coordinate with `stream`, `revision_epoch` and a per-actor `cut`.

### What that means for you

Use `BigInt` when an integer may exceed 2⁵³. Converting it to a `number` can lose precision. A string still needs conversion before arithmetic.

Here is how JavaScript handles `BigInt` in common operations.

| | Behaviour |
|---|---|
| `JSON.stringify(1n)` | **throws** `TypeError: Do not know how to serialize a BigInt` — and so does any object containing one |
| `1n + 1` | **throws** `TypeError: Cannot mix BigInt and other types` — mixed arithmetic needs an explicit conversion |
| `structuredClone(1n)` | works |
| `1n == 1` / `1n === 1` | `true` / `false` — loose equality crosses the types, strict equality does not |

`JSON.stringify` throws when an object contains a `BigInt`. Arithmetic that mixes a `BigInt` and a `number` throws a `TypeError` at runtime.

A `BigInt` can cross the code-mode host boundary through `structuredClone` and still fail when passed to `JSON.stringify` in the same program.

### Why the SDK does not simply cap integers at 2⁵³

- A 2⁵³ ceiling is not a fact about the value model. That limit comes from JavaScript's `number` type. Applying it to the value model would discard precision available in other languages.
- A canonical format based on JavaScript numbers would require other languages to reproduce JavaScript's arithmetic.
- With a 2⁵³ limit, callers would have to send epoch timestamps in nanoseconds as strings. The 64-bit integer type can carry them directly.

### Authoring expressions are unaffected

Numeric literals in authored callbacks stay reals, so `4` in an authored
expression is a `Float` and `x.length / 4` keeps evaluating in floating point exactly as it
does today. Integers come from CEL standard-library results, external data, or positions declared integral.
