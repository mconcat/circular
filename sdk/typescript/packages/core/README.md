# `@circular/core`

Build-free ESM runtime and TypeScript declarations for Circular v2 pipeline authoring. Tooling and
canonical executable bundles import this package directly as `@circular/core`.

Read a declaration from the source to its downstream actors. From a source endpoint, append a downstream catalog actor or connect to an existing target with `into(target.in.port)`. Detached constructors accept inlet maps for
cycles and forward references. This package declares new handles and handles for the current snapshot anchor. Projected GUI values and runtime actor identities are separate from both.

The public catalog contains every currently named v2 surface, preserves the exact child-boundary spellings,
and exposes both registered replicator spellings. It does not copy v1-only actors. Where a generated v2 registration is incomplete, the config and named ports use nominal unresolved types from `@circular/specs`. The declarations do not accept arbitrary dictionaries in their place.

`match(source)` (or `match()` followed by an incoming wire) is a captured constructor.
Its `ok` endpoint carries the input value and `err` carries the existing failure reason; the
Ok/Err tag stays outside the payload. Both endpoints can be wired with `into`, and `match`
is not an implicit chain method. Catalog generation owns the constructor and its specialized type.

Every constructor and fluent mutation is synchronous. It adds a protocol `DeclarationContentCommand` to the edit's command list installed by the host and returns a symbolic handle. This requires neither an RPC response nor a separate mutation IR. `@circular/core/internal` is a
host-adapter-only subpath that installs the command sink, pinned constructor resolver, reference allocator,
and snapshot-bound current handles. It is deliberately absent from the public package entry point.

```ts
import { input } from "@circular/core";

export const source = input({ label: "Samples", shape: "float" });
source.mount("samples", "request");
export const settled = source
  .debounce({ delay: 250n })
  .label("settled value");

export const observed = settled.tap();
observed.mount("settled", "result");
```

Each actor allocation has its own named export. `delay` is a bigint in milliseconds.
Send a floating-point sample through the `samples` request mount to observe settled emissions.

Registered string view kinds lower to `SetPresentation`. Structural static view values and explicit layout
gaps currently fail before emission because the existing protocol payload cannot round-trip them.
