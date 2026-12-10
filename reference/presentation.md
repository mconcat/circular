# Presentation and `.view()`

An actor's `.view(kind, config)` records `{ kind, config }` in
`presentation.view` through `SetPresentation`.
The kind is a string carried exactly as authored.
The config contains both shared presentation settings and data specific to the view.
Double-click a container or press **Enter** in its window to open its child scope. The instances view lists a replicator’s cells. The SDK exposes the recorded cell history through `instance.transitions`.
`.label(text)` names the actor outside its body; `heading` names the body itself.

`@circular/core` exports `ViewVocabulary`, `ViewVocabularyKey`, `ViewFieldRole`,
`ViewTone`, `ViewFieldPath`, `ViewTotal`, `ViewConfig`, `ViewConfigValue`,
`validateViewConfig` and `resolveViewConfig` from one vocabulary module.

## Type defaults and actor overrides

Type registration supplies a default config value.
An actor supplies overrides with `.view(kind, config)`.
Both use these keys.

| Key | Value | Meaning |
| --- | --- | --- |
| `heading` | String or `null` | Card body heading, also used as the table title. |
| `count_label` | String or `null` | Text beside a count already obtained from recorded facts. |
| `columns` | Array of `{ path: ViewFieldPath, label: string }`, or `null` | Declares the displayed columns, their order and their labels. Each path selects a value within a row. |
| `caption` | String or `null` | Authored context below the displayed content. |
| `total` | `{ outlet: string, path: ViewFieldPath }` or `null` | Selects an already recorded value from the named outlet. Its name comes from the existing port label or id. |
| `fields` | Partial map from `title`, `status`, `value` to `ViewFieldPath`, or `null` | Assigns semantic roles to fields within a recorded body. |
| `side` | `"emitted"`, `"arrivals"`, `"both"` or `null` | Declares which recorded rows the view reads: this actor's emissions, its arrivals, or both. |
| `rows` | `"latest"`, `"outlets"` or `null` | Selects either entries from the latest emission or one row per declared outlet. Each outlet row shows its latest emission, the emission time, and whether the outlet is wired. It does not count rows visible on screen. |
| `spark` | `"none"`, `"samples"` or `null` | Declares whether the view draws the sparkline of its inlet samples. |
| `tones` | `{ at: ViewFieldPath, kinds: Record<string, ViewTone> }` or `null` | Colours the messages that reach this actor by their kind. `at` selects the kind within each recorded arrival's body; `kinds` pairs a kind's text with one of `"request"`, `"pass"`, `"block"`, `"change"`, `"human"`, `"signal"`. |

The body role set is closed: `title`, `status`, `value`.
`side`, `rows` and `spark` each take one of the listed strings; any other value is rejected
through `CIRCULAR_VIEW_CONFIG_INVALID`.
The validator does not check which view kind reads a key.
A feed can use `title` for its source and `value` for its content.
Column paths bind labels to the selected values independently of object field order.
The projection array supplies the displayed column order.
Duplicate paths are rejected through `CIRCULAR_VIEW_CONFIG_INVALID`.
`tones` colours the messages that reach this actor in four places: the passages on the wires into it,
its band's ticks, a row's head in a view that lists its arrivals, and the marks on changed rows and the
status word in a view that draws the value of its arrivals.
For most of these elements, the view looks up the text at `at` in the arrival body and uses the matching tone from `kinds`. For the status word, it looks up the word itself.
A row's head takes a tone only when the head shows the `kind` member of the value received.
A title head or a port head takes no tone.
`at` is read in each recorded arrival's body as a `fields` path is.
Both `at` and `kinds` are required, and `kinds` may be empty.
If `kinds` has no matching entry or the arrival has no text at `at`, the view applies no tone. Both cases are valid.
Any other key inside `tones`, a path that is not a field path and a colour name outside the six
are rejected through `CIRCULAR_VIEW_CONFIG_INVALID`.
The caption does not duplicate the type's registered description.
No key changes a config key, port label, type label or type description.

A field path uses the `ExactPayloadPath` representation (as in `route.at` and
`replicator.at`): an array of String keys and nonnegative Int (`bigint`) indices.
Indices range from `0n` through `9223372036854775807n`.
`[]` selects the whole body.
`["body", "rows", 0n, "value"]` selects a nested member.
`["a.b"]` selects the literal key `a.b`; it is not a dotted path.
Numbers such as `0` are Float values, so they are not path indices.
The vocabulary selects recorded data; `total` does not compute a sum or a count.
Missing data stays missing.

## Resolution and removal

For each top-level key, `resolveViewConfig(actorConfig, typeDefault)` first checks the actor declaration. If the key is omitted, it uses the type default. If neither declares the key, the result omits it.
Setting a key to `null` removes it and suppresses its type default. An array or nested object replaces the entire default for that key.
For example, `{ fields: { value: ["body"] } }` replaces the entire default role map.
`fields: null` removes that map.
Omitting `columns` inherits the type default.
`columns: null` removes the default projection, so the interpreter derives columns.
`columns: []` explicitly displays no columns.
An empty string is an authored string, not an instruction to inherit.
A null or non-record config has no vocabulary keys.
View-specific scalar and array data remains part of the declaration.

```ts
import { resolveViewConfig } from "@circular/core";

const resolved = resolveViewConfig(
  { heading: null },
  { heading: "Weighted mean", count_label: "samples" },
);
// resolved is { count_label: "samples" }.
```

`validateViewConfig` checks the shared keys in both type defaults and actor overrides.
`.view()` and `.setPresentation()` call the same validator.
Invalid vocabulary throws a `TypeError` with code `CIRCULAR_VIEW_CONFIG_INVALID`.
The execution host preserves that code and the offending config path in its existing
diagnostic arguments.
Other config keys remain owned by the selected view.

## Examples

These calls use existing actor handles.
They add presentation declarations without changing the actor's computation.

Numeric view:

```ts
mean.view("trend", {
  heading: "Weighted mean",
  count_label: "samples",
  caption: "Current window",
});
```

Feed view, with a body containing `source` and `line`:

```ts
lines.view("feed", {
  heading: "Incoming lines",
  columns: [
    { path: ["source"], label: "Source" },
    { path: ["line"], label: "Value" },
  ],
  fields: { title: ["source"], value: ["line"] },
});
```

Table view, with recorded rows containing `source`, `contribution` and `updated`,
and a declared `total` outlet:

```ts
totals.view("table", {
  heading: "Contributions",
  columns: [
    { path: ["source"], label: "Source" },
    { path: ["contribution"], label: "What it contributes" },
    { path: ["updated"], label: "Updated" },
  ],
  caption: "Recorded contributions",
  total: { outlet: "total", path: [] },
});
```

Timing view:

```ts
clock.view("timing", {
  heading: "Periodic ticks",
  count_label: "ticks emitted",
});
```

Config form text belongs to type-level slots, not `.view()`.
`ConfigSlotMetadata` defines three String-or-null fields directly on each slot.
`label` names the slot, `description` supplies help, and `group` names a form group.
Null means no declared text.
The slot's existing path, shape, constraint and requirement still define the input.

```ts
import type { ConfigSlotMetadata } from "@circular/core";

const quietWindowText: ConfigSlotMetadata = {
  label: "Quiet window",
  description: "How long the inlet must stay quiet before the pending payload is emitted.",
  group: "Timing",
};
```

Response/output body roles, with `status` and `body` in the recorded response:

```ts
response.view("response", {
  heading: "Response",
  fields: { status: ["status"], value: ["body"] },
});
```

The same `fields` vocabulary applies to an `output` view.
A body with its own title can also declare `title: ["title"]`.

`SetPresentation` changes only supplied axes. Omitted axes keep their current values.
Use `setPresentation({ fixed: null })` to clear a placement. Optional axes accept
`null` to clear them; `collapsed` accepts only `true` or `false` when supplied.
An empty patch leaves every axis unchanged. Re-declaring an actor preserves its flags;
use `setFlags({ bypass, mute, pause })` to change all three switches explicitly.
